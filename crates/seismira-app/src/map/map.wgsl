// Map geometry: moves vertices in the Web Mercator unit square to NDC according
// to the centre and scale of the view. Horizontal repetition uses
// instance_index: each instance is a copy of the world (x + copy).

struct Uniforms {
    scale: vec2<f32>,   // world units → NDC (y flipped)
    center: vec2<f32>,  // view centre (world units)
    color: vec4<f32>,   // premultiplied alpha, the same colour space as egui
    first_copy: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

@vertex
fn vs(@location(0) pos: vec2<f32>, @builtin(instance_index) inst: u32) -> @builtin(position) vec4<f32> {
    let copy = u.first_copy + f32(inst);
    let p = (pos + vec2<f32>(copy, 0.0) - u.center) * u.scale;
    return vec4<f32>(p, 0.0, 1.0);
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return u.color;
}
