use std::fmt::Write;

pub fn pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (i, body) in objects.iter().enumerate() {
        writeln!(table, "{:010} 00000 n ", bytes.len()).unwrap();
        bytes.extend(format!("{} 0 obj\n", i + 1).bytes());
        bytes.extend(body);
        bytes.extend(b"\nendobj\n");
    }
    let pos = bytes.len();
    bytes.extend(
        format!(
            "{table}trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{pos}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    bytes
}
pub fn stream(dict: &str, bytes: &[u8]) -> Vec<u8> {
    let mut b = format!("<< {dict} /Length {} >>\nstream\n", bytes.len()).into_bytes();
    b.extend(bytes);
    b.extend(b"\nendstream");
    b
}
pub fn scene(content: &[&[u8]], array: bool) -> Vec<u8> {
    encoded_scene(content, array, false)
}
pub fn encoded_scene(content: &[&[u8]], array: bool, flate: bool) -> Vec<u8> {
    let mut refs = (0..content.len())
        .map(|i| format!("{} 0 R", i + 5))
        .collect::<Vec<_>>()
        .join(" ");
    if array {
        refs = format!("[{refs}]")
    }
    let mut objects=vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] /Resources <</XObject << /Im 4 0 R >> >> >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Contents {refs} >>").into_bytes(),
        stream("/Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /Width 2 /Height 1 /BitsPerComponent 8",&[0,255,0,0,0,255])];
    objects.extend(content.iter().enumerate().map(|(i, b)| {
        if flate {
            let key = if i % 2 == 0 {
                "/Filter/FlateDecode"
            } else {
                "/Filter[/FlateDecode]"
            };
            stream(key, &stored(b))
        } else {
            stream("", b)
        }
    }));
    pdf(&objects)
}
pub const PAINT: &[u8] =
    b"q /DeviceRGB cs 1 0 0 scn 0 0 12 8 re W n 0 0 16 8 re f Q q 8 0 0 4 4 0 cm /Im Do Q";

pub fn stored(content: &[u8]) -> Vec<u8> {
    let mut z = vec![0x78, 0x01];
    let mut data = content;
    loop {
        let (part, rest) = data.split_at(data.len().min(u16::MAX as usize));
        let len = part.len() as u16;
        z.push(u8::from(rest.is_empty()));
        z.extend(len.to_le_bytes());
        z.extend((!len).to_le_bytes());
        z.extend(part);
        if rest.is_empty() {
            break;
        }
        data = rest;
    }
    let (a, b) = content.iter().fold((1u32, 0u32), |(a, b), c| {
        ((a + *c as u32) % 65521, (b + a + *c as u32) % 65521)
    });
    z.extend(((b << 16) | a).to_be_bytes());
    z
}
/// Posiciones donde el contenido se puede repartir entre varios flujos. Solo
/// entre tokens (ISO 32000-2, 7.7.3.3), nunca dentro de un comentario.
#[allow(dead_code)]
pub fn boundaries(content: &[u8]) -> Vec<usize> {
    let blank = |i: usize| content.get(i).is_some_and(u8::is_ascii_whitespace);
    (0..=content.len())
        .filter(|&i| {
            let line = content[..i].rsplit(|&b| b == b'\n').next().unwrap();
            i == 0 || i == content.len() || (!line.contains(&b'%') && (blank(i) || blank(i - 1)))
        })
        .collect()
}
/// Bloques cuadráticos con y sin valor absoluto, y bloques de enteros.
/// Todos admiten una versión reducida del programa.
#[allow(dead_code)]
pub fn long_functions() -> [String; 4] {
    let step = "2 copy dup mul exch dup mul add 4 lt { 2 copy mul 2 mul 3 1 roll dup mul exch dup mul sub neg 4 index add exch 3 index add 3 2 roll 1 add 3 1 roll } if ";
    let quadratic = format!(
        "{{ 0 0 0 {} pop pop 301 div 3 1 roll pop pop dup 1 exch sub 0 }}",
        step.repeat(301)
    );
    let absolute = quadratic.replace("sub neg", "sub neg abs");
    let mut modular = String::from("{ cvi exch cvi exch ");
    for i in 0..400 {
        modular += &format!("dup dup mul {} add 3 2 roll add 997 mod ", 919 * i % 997);
    }
    let tail = [
        "997 div exch 997 div exch 2 copy add 2 div }",
        // El final con saltos no se puede evaluar por columnas.
        "997 div exch 997 div exch 2 copy gt { 2 copy sub } { 0 } ifelse }",
    ];
    let [plain, jumps] = tail.map(|t| format!("{modular}{t}"));
    [quadratic, absolute, plain, jumps]
}
