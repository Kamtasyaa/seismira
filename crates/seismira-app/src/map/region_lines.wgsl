// Region border highlighting: thick lines in screen scale. Each border segment
// is a quad of two triangles; the vertices carry the two ends of the segment
// (a, b), the side in the perpendicular direction (side = ±1) and which end
// they are at (end = 0/1). The width and the square cap extension are applied
// in the vertex shader in pixels, so the line width stays constant when zooming
// and the geometry is not regenerated. Colour and opacity (blinking) come from
// the uniform.

struct LineUniforms {
    scale: vec2<f32>,      // world units → NDC
    center: vec2<f32>,
    viewport: vec2<f32>,   // physical pixels
    half_width: f32,       // pixels
    first_copy: f32,
    color: vec4<f32>,      // premultiplied alpha
};

@group(0) @binding(0) var<uniform> u: LineUniforms;

struct VsIn {
    @location(0) a: vec2<f32>,
    @location(1) b: vec2<f32>,
    @location(2) side: f32,
    @location(3) end: f32,
};

@vertex
fn vs(v: VsIn, @builtin(instance_index) inst: u32) -> @builtin(position) vec4<f32> {
    let copy = vec2<f32>(u.first_copy + f32(inst), 0.0);
    let pa = (v.a + copy - u.center) * u.scale;
    let pb = (v.b + copy - u.center) * u.scale;
    let half_vp = u.viewport * 0.5;
    let d = (pb - pa) * half_vp;
    let len = length(d);
    var dir = vec2<f32>(1.0, 0.0);
    if (len > 1e-6) {
        dir = d / len;
    }
    let n = vec2<f32>(-dir.y, dir.x);
    let base = mix(pa, pb, v.end);
    let off_px = n * v.side * u.half_width + dir * (v.end * 2.0 - 1.0) * u.half_width;
    return vec4<f32>(base + off_px / half_vp, 0.0, 1.0);
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return u.color;
}
