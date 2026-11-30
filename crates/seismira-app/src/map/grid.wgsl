// Sarsıntı ızgarası katmanı. Doku enlem/boylam ızgarasındadır (r: son
// Shindo sınıfı, veri yoksa < 0; g: S varışı, s; b: bir sınıf yükselme
// süresi, s). Parça gölgelendiricisi ekran noktasını Mercator'dan
// enlem/boylama çevirip hücreyi okur; ince ızgarada yeniden örnekleme yok
// (kaba ön sonuçta komşular karıştırılır, `blend_cells`). Görünen sınıf
// zamanın saf fonksiyonu: S ulaştıktan sonra 1'den başlayıp her `b`
// saniyede bir artar (shaking::SiteResult::shindo_at ile aynı kural).

struct GridUniforms {
    scale: vec2<f32>,
    center: vec2<f32>,
    // Izgaranın Mercator sınır kutusu (x0, y0 kuzey, x1, y1 güney).
    bbox: vec4<f32>,
    north: f32,
    cell: f32,
    first_copy: f32,
    t: f32,
    opacity: f32,
    // 1: kaba ön sonuç, komşu hücre renkleri çift doğrusal karıştırılır
    // (bloklu görünmesin); 0: ince ızgara, hücre olduğu gibi.
    blend_cells: f32,
    _pad1: f32,
    _pad2: f32,
    colors: array<vec4<f32>, 10>,
};

@group(0) @binding(0) var<uniform> u: GridUniforms;
@group(0) @binding(1) var cells: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) inst: u32) -> VsOut {
    // İki üçgenlik dörtgen.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let c = corners[vi];
    let world = vec2<f32>(mix(u.bbox.x, u.bbox.z, c.x), mix(u.bbox.y, u.bbox.w, c.y));
    let copy = u.first_copy + f32(inst);
    let p = (world + vec2<f32>(copy, 0.0) - u.center) * u.scale;
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.world = world;
    return out;
}

const PI: f32 = 3.14159265358979;

// Hücrenin bu andaki rengi (alfa 1) ya da boş / henüz sarsılmamış (alfa 0).
fn cell_color(col: i32, row: i32, dims: vec2<i32>) -> vec4<f32> {
    if (col < 0 || row < 0 || col >= dims.x || row >= dims.y) {
        return vec4<f32>(0.0);
    }
    let v = textureLoad(cells, vec2<i32>(col, row), 0);
    let final_class = v.r;
    let t_s = v.g;
    if (final_class < 1.0 || u.t < t_s) {
        return vec4<f32>(0.0);
    }
    let shown = min(final_class, 1.0 + floor((u.t - t_s) / v.b + 1e-6));
    return vec4<f32>(u.colors[u32(shown)].rgb, 1.0);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(cells));
    let dlon = (in.world.x - u.bbox.x) * 360.0;
    let lat = degrees(atan(sinh(PI * (1.0 - 2.0 * in.world.y))));
    let fx = dlon / u.cell;
    let fy = (u.north - lat) / u.cell;
    if (u.blend_cells < 0.5) {
        let c = cell_color(i32(floor(fx)), i32(floor(fy)), dims);
        if (c.a < 0.5) {
            discard;
        }
        return vec4<f32>(c.rgb * u.opacity, u.opacity);
    }
    // Kaba ön sonuç: dört komşu hücre merkezi arasında çift doğrusal
    // karışım (önceden çarpılmış alfa); boş komşu kenarı yumuşatır.
    let gx = fx - 0.5;
    let gy = fy - 0.5;
    let c0 = i32(floor(gx));
    let r0 = i32(floor(gy));
    let tx = gx - floor(gx);
    let ty = gy - floor(gy);
    let a = cell_color(c0, r0, dims);
    let b = cell_color(c0 + 1, r0, dims);
    let c = cell_color(c0, r0 + 1, dims);
    let d = cell_color(c0 + 1, r0 + 1, dims);
    let top = mix(vec4<f32>(a.rgb * a.a, a.a), vec4<f32>(b.rgb * b.a, b.a), tx);
    let bottom = mix(vec4<f32>(c.rgb * c.a, c.a), vec4<f32>(d.rgb * d.a, d.a), tx);
    let m = mix(top, bottom, ty);
    if (m.a < 0.02) {
        discard;
    }
    return m * u.opacity;
}
