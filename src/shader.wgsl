//! PicToRest shaders: photo rendering with non-destructive adjustments and a
//! tiny UI pipeline for quads, thumbnails and bitmap text.
//!
//! All colours arrive in sRGB textures and are sampled to linear, then written
//! to an sRGB surface. The UI texture is the 128x128 glyph atlas.

struct ImageParams {
    // Bounds in NDC: x0, y0, x1, y1.
    rect: vec4<f32>,
    // Source region in the texture: u0, v0, u1, v1.
    uv_rect: vec4<f32>,
    // Crop in normalized source space: x, y, w, h.
    crop: vec4<f32>,
    // exposure (EV), brightness, contrast, saturation.
    adjust: vec4<f32>,
    // temperature, invert, grayscale, opacity.
    extra: vec4<f32>,
    // rotation (0..3), flip_h, flip_v, crop_enabled.
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: ImageParams;
@group(0) @binding(1) var image_tex: texture_2d<f32>;
@group(0) @binding(2) var image_sampler: sampler;

struct ImageOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

const CORNERS: array<vec2<f32>, 6> = array<vec2<f32>, 6>(
    vec2<f32>(0.0, 0.0),
    vec2<f32>(1.0, 0.0),
    vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, 1.0),
    vec2<f32>(1.0, 0.0),
    vec2<f32>(1.0, 1.0),
);

@vertex
fn vs_image(@builtin(vertex_index) index: u32) -> ImageOut {
    let corner = CORNERS[index];
    let position = mix(params.rect.xy, params.rect.zw, corner);
    var uv = corner;

    if (params.flags.y > 0.5) {
        uv.x = 1.0 - uv.x;
    }
    if (params.flags.z > 0.5) {
        uv.y = 1.0 - uv.y;
    }

    let quarter = u32(params.flags.x + 0.5) % 4u;
    var rotated = uv;
    if (quarter == 1u) {
        rotated = vec2<f32>(uv.y, 1.0 - uv.x);
    } else if (quarter == 2u) {
        rotated = vec2<f32>(1.0 - uv.x, 1.0 - uv.y);
    } else if (quarter == 3u) {
        rotated = vec2<f32>(1.0 - uv.y, uv.x);
    }

    if (params.flags.w > 0.5) {
        rotated = params.crop.xy + rotated * params.crop.zw;
    }

    let texture_uv = params.uv_rect.xy + rotated * (params.uv_rect.zw - params.uv_rect.xy);
    var out: ImageOut;
    out.position = vec4<f32>(position, 0.0, 1.0);
    out.uv = texture_uv;
    return out;
}

@fragment
fn fs_image(in: ImageOut) -> @location(0) vec4<f32> {
    var color = textureSample(image_tex, image_sampler, in.uv);

    // Exposure is linear in light.
    color = vec4<f32>(color.rgb * exp2(params.adjust.x), color.a);
    // Brightness shifts middle gray.
    color = vec4<f32>(color.rgb + params.adjust.y * 0.35, color.a);
    // Contrast expands around 0.5.
    let contrast = 1.0 + params.adjust.z;
    color = vec4<f32>((color.rgb - vec3<f32>(0.5)) * contrast + vec3<f32>(0.5), color.a);
    // Saturation mixes with luma.
    let luma = dot(color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let saturation = clamp(1.0 + params.adjust.w, 0.0, 2.0);
    color = vec4<f32>(mix(vec3<f32>(luma), color.rgb, saturation), color.a);
    // Temperature: warm on red, cool on blue.
    let temp = params.extra.x;
    color = vec4<f32>(
        vec3<f32>(color.r * (1.0 + temp * 0.18), color.g, color.b * (1.0 - temp * 0.18)),
        color.a,
    );
    if (params.extra.z > 0.5) {
        let gray = dot(color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        color = vec4<f32>(vec3<f32>(gray), color.a);
    }
    if (params.extra.y > 0.5) {
        color = vec4<f32>(vec3<f32>(1.0) - color.rgb, color.a);
    }
    color = vec4<f32>(clamp(color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), color.a);
    return vec4<f32>(color.rgb, color.a * params.extra.w);
}

// --- UI pipeline -----------------------------------------------------------

struct UiVertex {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    // Size in pixels (x, y) and corner radius in pixels (z).
    @location(3) shape: vec4<f32>,
};

struct UiOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) local: vec2<f32>,
    @location(3) shape: vec4<f32>,
};

@group(0) @binding(0) var ui_tex: texture_2d<f32>;
@group(0) @binding(1) var ui_sampler: sampler;

@vertex
fn vs_ui(@builtin(vertex_index) index: u32, vertex: UiVertex) -> UiOut {
    let corner = CORNERS[index];
    let position = mix(vertex.rect.xy, vertex.rect.zw, corner);
    let uv = mix(vertex.uv.xy, vertex.uv.zw, corner);
    var out: UiOut;
    out.position = vec4<f32>(position, 0.0, 1.0);
    out.uv = uv;
    out.color = vertex.color;
    out.local = corner;
    out.shape = vertex.shape;
    return out;
}

@fragment
fn fs_ui(in: UiOut) -> @location(0) vec4<f32> {
    let texel = textureSample(ui_tex, ui_sampler, in.uv);
    var alpha = texel.a * in.color.a;
    // Rounded corners: signed distance to a box with radius `shape.z`.
    if (in.shape.z > 0.0 && in.shape.x > 0.0 && in.shape.y > 0.0) {
        let half_size = in.shape.xy * 0.5;
        let point = abs((in.local - vec2<f32>(0.5)) * in.shape.xy);
        let radius = min(in.shape.z, min(half_size.x, half_size.y));
        let inner = max(half_size - vec2<f32>(radius), vec2<f32>(0.0));
        let distance = length(max(point - inner, vec2<f32>(0.0))) - radius;
        alpha = alpha * clamp(0.5 - distance, 0.0, 1.0);
    }
    return vec4<f32>(texel.rgb * in.color.rgb, alpha);
}
