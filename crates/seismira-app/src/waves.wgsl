// Tsunami wave propagation: one step of the leap-frog scheme for the linear
// long-wave equations on the sphere (IOC Manuals and Guides 35, 1997, Part 2,
// Eqs. 8-11 and 14). The same scheme and coefficients as seismira-core
// `swe::Solver`; see the comments there.

struct Params {
    width: u32,
    height: u32,
    // g dt / (R ds)
    r4: f32,
    g: f32,
};

struct Row {
    r1: f32,
    r2: f32,
    cos_n: f32,
    cos_s: f32,
};

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> rows: array<Row>;
@group(0) @binding(2) var<storage, read> depth: array<f32>;
@group(0) @binding(3) var<storage, read_write> eta: array<f32>;
// Flux through the eastern / southern face of each cell.
@group(0) @binding(4) var<storage, read_write> flux_e: array<f32>;
@group(0) @binding(5) var<storage, read_write> flux_s: array<f32>;

// Depth at a face; 0 (no flux) next to land.
fn face(a: f32, b: f32) -> f32 {
    return select(0.0, 0.5 * (a + b), a > 0.0 && b > 0.0);
}

@compute @workgroup_size(64, 1)
fn momentum(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.width || id.y >= p.height) {
        return;
    }
    let i = id.y * p.width + id.x;
    let d = depth[i];
    if (d <= 0.0) {
        return;
    }
    let e = eta[i];
    if (id.x + 1u < p.width) {
        flux_e[i] -= rows[id.y].r2 * face(d, depth[i + 1u]) * (eta[i + 1u] - e);
    }
    if (id.y + 1u < p.height) {
        flux_s[i] -= p.r4 * face(d, depth[i + p.width]) * (eta[i + p.width] - e);
    }
}

@compute @workgroup_size(64, 1)
fn continuity(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.width || id.y >= p.height) {
        return;
    }
    let i = id.y * p.width + id.x;
    let d = depth[i];
    if (d <= 0.0) {
        return;
    }
    // Open boundary: the outgoing flux is sqrt(g h) eta.
    let out = sqrt(p.g * d) * eta[i];
    var east = out;
    var west = -out;
    var south = out;
    var north = -out;
    if (id.x + 1u < p.width) {
        east = flux_e[i];
    }
    if (id.x > 0u) {
        west = flux_e[i - 1u];
    }
    if (id.y + 1u < p.height) {
        south = flux_s[i];
    }
    if (id.y > 0u) {
        north = flux_s[i - p.width];
    }
    let r = rows[id.y];
    eta[i] -= r.r1 * (east - west + south * r.cos_s - north * r.cos_n);
}
