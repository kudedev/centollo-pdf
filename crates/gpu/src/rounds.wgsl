// Rondas modulares de dos registros. El módulo y las constantes son datos, así
// que el programa es el mismo para todos los documentos.
//
// Todos los valores son enteros guardados en f32. Con m <= 4095, cualquier suma
// parcial de k·y + c + x queda por debajo de 2^24 y es exacta aunque el
// compilador reordene o fusione operaciones, como permite WGSL. El cociente
// aproximado se redondea al entero más próximo. Su error relativo es inferior a
// 2^-22 y el cociente no pasa de 4097, así que |v - q·m| <= 0,51·m. Es el mismo
// resto con otro representante, también exacto. Al final se lleva a [0, m).
struct Params {
    // Pares de rondas, en elementos de `terms`. Múltiplos de 8.
    begin: u32,
    end: u32,
    count: u32,
    modulus: f32,
    inverse: f32,
}
@group(0) @binding(0) var<uniform> p: Params;
// Factor y sumando de dos rondas. Un factor negativo pide el cuadrado.
@group(0) @binding(1) var<storage, read> terms: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> states: array<u32>;

fn next(x: f32, y: f32, k: f32, c: f32) -> f32 {
    let v = select(k, y, k < 0.0) * y + (c + x);
    return v - round(v * p.inverse) * p.modulus;
}
fn pair(s: vec2<f32>, t: vec4<f32>) -> vec2<f32> {
    let x = next(s.x, s.y, t.x, t.y);
    return vec2<f32>(x, next(s.y, x, t.z, t.w));
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.count) {
        return;
    }
    let packed = states[id.x];
    var s = vec2<f32>(f32(packed & 0xffffu), f32(packed >> 16u));
    // Ocho pares por vuelta reparten el contador que añade wgpu a cada bucle.
    for (var i = p.begin; i < p.end; i += 8u) {
        s = pair(s, terms[i]);
        s = pair(s, terms[i + 1u]);
        s = pair(s, terms[i + 2u]);
        s = pair(s, terms[i + 3u]);
        s = pair(s, terms[i + 4u]);
        s = pair(s, terms[i + 5u]);
        s = pair(s, terms[i + 6u]);
        s = pair(s, terms[i + 7u]);
    }
    s = select(s, s + p.modulus, s < vec2<f32>(0.0));
    states[id.x] = u32(s.x) | (u32(s.y) << 16u);
}
