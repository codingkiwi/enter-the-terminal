// Post-processing: a separable blur for the glow, and the final pass that
// combines the sharp picture with glow, tint, scanlines and the CRT extras.

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// One triangle that covers the whole target.
@vertex
fn vs(@builtin(vertex_index) index: u32) -> VertexOutput {
    var out: VertexOutput;
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    out.uv = uv;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return out;
}

// ---- Blur ----

struct Blur {
    step: vec2<f32>,
    pad: vec2<f32>,
};

@group(0) @binding(0) var blur_src: texture_2d<f32>;
@group(0) @binding(1) var blur_sampler: sampler;
@group(0) @binding(2) var<uniform> blur: Blur;

@fragment
fn fs_blur(in: VertexOutput) -> @location(0) vec4<f32> {
    var color = textureSampleLevel(blur_src, blur_sampler, in.uv, 0.0).rgb * 0.227027;
    var weights = array<f32, 4>(0.1945946, 0.1216216, 0.054054, 0.016216);
    for (var i = 0; i < 4; i++) {
        let offset = blur.step * f32(i + 1);
        color += textureSampleLevel(blur_src, blur_sampler, in.uv + offset, 0.0).rgb * weights[i];
        color += textureSampleLevel(blur_src, blur_sampler, in.uv - offset, 0.0).rgb * weights[i];
    }
    return vec4<f32>(color, 1.0);
}

// ---- Final pass ----

struct Params {
    resolution: vec2<f32>,
    time: f32,
    curvature: f32,
    scanline: f32,
    glow: f32,
    vignette: f32,
    flicker: f32,
    noise: f32,
    tint_amount: f32,
    scan_period: f32,
    aberration: f32,
    tint: vec4<f32>,
};

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var glow_tex: texture_2d<f32>;
@group(0) @binding(2) var scene_sampler: sampler;
@group(0) @binding(3) var<uniform> params: Params;

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(123.34, 456.21));
    let r = q + dot(q, q + 45.32);
    return fract(r.x * r.y);
}

fn rgb_to_hsv(c: vec3<f32>) -> vec3<f32> {
    let k = vec4<f32>(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    let p = mix(vec4<f32>(c.bg, k.wz), vec4<f32>(c.gb, k.xy), step(c.b, c.g));
    let q = mix(vec4<f32>(p.xyw, c.r), vec4<f32>(c.r, p.yzx), step(p.x, c.r));
    let d = q.x - min(q.w, q.y);
    let e = 1.0e-10;
    return vec3<f32>(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
}

fn hsv_to_rgb(c: vec3<f32>) -> vec3<f32> {
    let k = vec4<f32>(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
    let p = abs(fract(c.xxx + k.xyz) * 6.0 - k.www);
    return c.z * mix(k.xxx, clamp(p - k.xxx, vec3<f32>(0.0), vec3<f32>(1.0)), c.y);
}

// Squeezes the colour wheel into a narrow band around the phosphor hue: the
// screen reads as one colour, yet reds, blues and yellows remain different
// shades. Greys and whites take on the phosphor colour; brightness is kept.
fn phosphor(color: vec3<f32>) -> vec3<f32> {
    let hsv = rgb_to_hsv(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)));
    let hue = params.tint.x;
    var offset = fract(hsv.x - hue + 0.5) - 0.5;
    offset *= params.tint.y * smoothstep(0.05, 0.3, hsv.y);
    let mapped = hsv_to_rgb(vec3<f32>(fract(hue + offset), max(hsv.y, params.tint.z), hsv.z));
    return mix(color, mapped, params.tint_amount);
}

@fragment
fn fs_final(in: VertexOutput) -> @location(0) vec4<f32> {
    // Barrel distortion, scaled so the middle of each edge stays put.
    let centered = in.uv * 2.0 - 1.0;
    let r2 = dot(centered, centered);
    let warped = centered * (1.0 + params.curvature * r2) / (1.0 + params.curvature);
    let uv = warped * 0.5 + 0.5;

    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    var color: vec3<f32>;
    if (params.aberration > 0.0) {
        let shift = centered * params.aberration / params.resolution;
        color = vec3<f32>(
            textureSampleLevel(scene, scene_sampler, uv + shift, 0.0).r,
            textureSampleLevel(scene, scene_sampler, uv, 0.0).g,
            textureSampleLevel(scene, scene_sampler, uv - shift, 0.0).b,
        );
    } else {
        color = textureSampleLevel(scene, scene_sampler, uv, 0.0).rgb;
    }
    let glow = textureSampleLevel(glow_tex, scene_sampler, uv, 0.0).rgb;
    color = phosphor(color) + phosphor(glow) * params.glow;

    // Scanlines follow the curved picture.
    let scan = 0.5 + 0.5 * cos(uv.y * params.resolution.y / params.scan_period * 6.2831853);
    color *= 1.0 - params.scanline * (1.0 - scan);
    color *= 1.0 + params.scanline * 0.35;

    // Darker towards the corners.
    color *= 1.0 - params.vignette * pow(r2 * 0.5, 1.5);

    if (params.flicker > 0.0) {
        color *= 1.0 - params.flicker * (0.5 + 0.5 * sin(params.time * 57.0));
        // A faint bright band that rolls slowly down the screen.
        let band = fract(uv.y - params.time * 0.11);
        color *= 1.0 + 0.06 * smoothstep(0.92, 1.0, band);
    }
    if (params.noise > 0.0) {
        let grain = hash(in.position.xy + vec2<f32>(params.time * 61.0, params.time * 17.0));
        color += (grain - 0.5) * params.noise;
    }

    return vec4<f32>(color, 1.0);
}
