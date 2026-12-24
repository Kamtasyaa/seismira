// Tsunami wave layer: the sea level between two recorded images (codes with a
// square root scale, seismira-core `swe::FrameSpec`). Drawn below the land, so
// the coast stays sharp.

struct WaveUniforms {
    scale: vec2<f32>,
    center: vec2<f32>,
    // Mercator bounding box (x0, y0 north, x1, y1 south).
    bbox: vec4<f32>,
    north: f32,
    // Extent (degrees) in longitude and latitude.
    size_lon: f32,
    size_lat: f32,
    first_copy: f32,
    // Weight of the second image.
    mix: f32,
    // Level (m) of the largest code.
    level: f32,
    // Levels (m) at which the colour starts and is full.
    low: f32,
    high: f32,
    crest: vec4<f32>,
    trough: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: WaveUniforms;
@group(0) @binding(1) var image_a: texture_2d<f32>;
@group(0) @binding(2) var image_b: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) inst: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let c = corners[vi];
    let world = vec2<f32>(mix(u.bbox.x, u.bbox.z, c.x), mix(u.bbox.y, u.bbox.w, c.y));
    let copy = u.first_copy + f32(inst);
    var out: VsOut;
    out.pos = vec4<f32>((world + vec2<f32>(copy, 0.0) - u.center) * u.scale, 0.0, 1.0);
    out.world = world;
    return out;
}

const PI: f32 = 3.14159265358979;

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let lat = degrees(atan(sinh(PI * (1.0 - 2.0 * in.world.y))));
    let uv = vec2<f32>(
        (in.world.x - u.bbox.x) * 360.0 / u.size_lon,
        (u.north - lat) / u.size_lat,
    );
    let a = textureSampleLevel(image_a, samp, uv, 0.0).r;
    let b = textureSampleLevel(image_b, samp, uv, 0.0).r;
    let code = mix(a, b, u.mix);
    let v = code * code * u.level;
    // Logarithmic between the two levels: the wave stays visible while it
    // spreads out over the ocean; the exponent strengthens small waves.
    let x = clamp(log(max(v, 1e-6) / u.low) / log(u.high / u.low), 0.0, 1.0);
    let k = pow(x, 0.75);
    let color = select(u.trough, u.crest, code > 0.0);
    let alpha = color.a * k;
    return vec4<f32>(color.rgb * alpha, alpha);
}
