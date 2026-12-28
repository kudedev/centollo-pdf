//! CMap predefinidos de la tabla 116 de ISO 32000-2, texto de las colecciones
//! de caracteres de Adobe y fuente de sustitución.
use super::cmap::{Encoding, Rows, Space};
use super::*;
use std::borrow::Cow;
use std::sync::LazyLock;

fn unpack(bytes: &[u8], limit: usize) -> Option<Vec<u8>> {
    let d = Dict::from([(b"Filter".to_vec(), Value::Name(b"FlateDecode".to_vec()))]);
    filters::decode(&d, bytes, limit).ok()
}

/// El lector, el compositor y el generador de subconjuntos comparten
/// una única descompresión durante la vida del proceso.
pub(in crate::native) fn font_bytes() -> Result<&'static [u8]> {
    static DATA: LazyLock<Option<Vec<u8>>> = LazyLock::new(join_blocks);
    DATA.as_deref().ok_or(Error::Pdf("fuente CJK"))
}
/// Descomprime a la vez los bloques independientes que prepara build.rs. En un
/// solo flujo, el primer carácter chino de un documento esperaría por todos.
fn join_blocks() -> Option<Vec<u8>> {
    let packed: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cjk-font.blocks"));
    let (words, _) = packed.as_chunks::<4>();
    let word = |i: usize| words.get(i).map(|w| u32::from_le_bytes(*w) as usize);
    let (size, block, count) = (word(0)?, word(1)?, word(2)?);
    let mut blocks = Vec::with_capacity(count);
    let mut rest = packed.get(4 * (3 + count)..)?;
    for i in 0..count {
        blocks.push(rest.split_off(..word(3 + i)?)?);
    }
    let mut font = vec![0; size];
    let work = std::sync::Mutex::new(font.chunks_mut(block).zip(blocks));
    let failed = std::sync::atomic::AtomicBool::new(false);
    let run = || loop {
        let next = work.lock().ok().and_then(|mut work| work.next());
        let Some((out, data)) = next else { break };
        let length = out.len();
        let (written, status) = zlib_rs::decompress_slice(out, data, Default::default());
        if status != zlib_rs::ReturnCode::Ok || written.len() != length {
            failed.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..crate::workers::maximum().min(count).min(8) {
            let _ = std::thread::Builder::new().spawn_scoped(scope, run);
        }
        run();
    });
    (!failed.into_inner()).then_some(font)
}
#[test]
fn font_blocks_match_the_original_file() {
    let whole = include_bytes!("../../../assets/cjk/DroidSansFallbackFull.ttf.z");
    assert_eq!(font_bytes().unwrap(), unpack(whole, 5 << 20).unwrap());
}

pub(super) fn fallback() -> Result<ScalerFont> {
    static FONT: LazyLock<Option<skrifa::Font>> =
        LazyLock::new(|| skrifa::Font::new(font_bytes().ok()?, 0));
    let face = FONT.as_ref().ok_or(Error::Pdf("fuente CJK"))?.clone();
    Ok(ScalerFont::force_unhinted(face, Some(1.)))
}

macro_rules! table {
    ($name:literal) => {{
        static DATA: LazyLock<Option<Vec<u8>>> = LazyLock::new(|| {
            unpack(
                include_bytes!(concat!("../../../assets/cjk/", $name, ".z")),
                1 << 20,
            )
        });
        DATA.as_deref()
    }};
}

const fn space(width: usize, first: u32, last: u32) -> Space {
    Space {
        width,
        first: first.to_be_bytes(),
        last: last.to_be_bytes(),
    }
}

/// CMap predefinido por su nombre.
pub(super) fn predefined(name: &[u8]) -> Result<Encoding> {
    let missing = Error::Unsupported("codificación CID");
    let (base, axis) = name.split_at(name.len().saturating_sub(2));
    let data = match base {
        b"UniGB-UTF16" => table!("UniGB-UTF16"),
        b"UniGB-UCS2" => table!("UniGB-UCS2"),
        b"UniCNS-UTF16" => table!("UniCNS-UTF16"),
        b"UniCNS-UCS2" => table!("UniCNS-UCS2"),
        b"UniJIS-UTF16" => table!("UniJIS-UTF16"),
        b"UniJIS-UCS2" => table!("UniJIS-UCS2"),
        b"UniKS-UTF16" => table!("UniKS-UTF16"),
        b"UniKS-UCS2" => table!("UniKS-UCS2"),
        _ => return packed(name)?.ok_or(missing),
    }
    .ok_or(Error::Pdf("tabla CJK"))?;
    let (length, rows) = data
        .split_first_chunk::<4>()
        .ok_or(Error::Pdf("cabecera CMap"))?;
    let (horizontal, vertical) = rows
        .split_at_checked(u32::from_be_bytes(*length) as usize)
        .ok_or(Error::Pdf("rangos CMap"))?;
    // Los pares suplentes y los códigos de dos bytes no coinciden en valor.
    let both = |rows: &'static [u8]| -> Rows {
        let rows = Cow::Borrowed(rows);
        [Cow::default(), rows.clone(), Cow::default(), rows]
    };
    let mut spaces = vec![
        space(2, 0x0000_0000, 0xd7ff_0000),
        space(2, 0xe000_0000, 0xffff_0000),
    ];
    if base.ends_with(b"UTF16") {
        spaces.push(space(4, 0xd800_dc00, 0xdbff_dfff));
    }
    // Los controles se muestran como un espacio.
    let mut blanks = Rows::default();
    blanks[1] = Cow::Borrowed(&[0, 0, 0, 0, 0, 0x1f, 0, 1]);
    let mut map = Encoding::new(spaces, both(horizontal), blanks, None)?;
    match axis {
        b"-H" => (),
        b"-V" => {
            let base = Some(Box::new(map));
            map = Encoding::new(Vec::new(), both(vertical), Rows::default(), base)?.with_mode(true);
        }
        _ => return Err(missing),
    }
    map.unicode = true;
    map.predefined = true;
    Ok(map)
}

/// Mapa del archivo común que genera checks/cjk.py.
fn packed(name: &[u8]) -> Result<Option<Encoding>> {
    let data = table!("predefined").ok_or(Error::Pdf("tabla CJK"))?;
    let mut rest = data;
    while !rest.is_empty() {
        let entry = Entry::read(&mut rest).ok_or(Error::Pdf("tabla CJK"))?;
        if entry.name != name {
            continue;
        }
        let base = match entry.parent {
            b"" => None,
            base => Some(Box::new(predefined(base)?)),
        };
        let mut map = Encoding::new(entry.spaces, entry.rows, entry.blanks, base)?;
        map.unicode = name.starts_with(b"Uni");
        map.predefined = true;
        return Ok(Some(map.with_mode(name.ends_with(b"V"))));
    }
    Ok(None)
}

struct Entry {
    name: &'static [u8],
    parent: &'static [u8],
    spaces: Vec<Space>,
    blanks: Rows,
    rows: Rows,
}
impl Entry {
    fn read(data: &mut &'static [u8]) -> Option<Self> {
        fn word(data: &mut &'static [u8]) -> Option<&'static [u8]> {
            let n = *data.split_off_first()?;
            data.split_off(..usize::from(n))
        }
        fn limits(data: &mut &'static [u8]) -> Option<(usize, [u8; 4], [u8; 4])> {
            let width = usize::from(*data.split_off_first()?);
            let first = *data.split_off(..4)?.first_chunk()?;
            let last = *data.split_off(..4)?.first_chunk()?;
            Some((width, first, last))
        }
        let name = word(data)?;
        let parent = word(data)?;
        let spaces = (0..*data.split_off_first()?)
            .map(|_| {
                let (width, first, last) = limits(data)?;
                Some(Space { width, first, last })
            })
            .collect::<Option<_>>()?;
        // Los rangos sin glifo de estos mapas son de un byte.
        let mut blank = Vec::new();
        for _ in 0..*data.split_off_first()? {
            let (1, [first, ..], [last, ..]) = limits(data)? else {
                return None;
            };
            blank.extend([0, 0, 0, first, 0, last - first]);
            blank.extend(data.split_off(..2)?);
        }
        let mut blanks = Rows::default();
        blanks[0] = Cow::Owned(blank);
        let mut rows = Rows::default();
        for row in &mut rows {
            let n = u32::from_be_bytes(*data.split_off(..4)?.first_chunk()?);
            *row = Cow::Borrowed(data.split_off(..n as usize * 8)?);
        }
        Some(Self {
            name,
            parent,
            spaces,
            blanks,
            rows,
        })
    }
}

/// Texto de cada CID de una colección de Adobe (9.10.2).
#[derive(Clone, Copy)]
pub(super) struct Collection(&'static [&'static str]);

impl Collection {
    pub fn find(doc: &Document, font: &Dict) -> Option<Self> {
        macro_rules! lines {
            ($name:literal) => {{
                static LINES: LazyLock<Option<Vec<&'static str>>> = LazyLock::new(|| {
                    let text = std::str::from_utf8(table!($name)?).ok()?;
                    Some(text.split('\n').collect())
                });
                LINES.as_deref()
            }};
        }
        let info = doc.resolve(font.opt("CIDSystemInfo")?).ok()?;
        let info = info.dict().ok()?;
        let text = |key| match info.opt(key).map(|v| doc.resolve(v)) {
            Some(Ok(Value::Bytes(v))) => Some(v),
            _ => None,
        };
        if text("Registry")? != b"Adobe" {
            return None;
        }
        match text("Ordering")?.as_slice() {
            b"GB1" => lines!("GB1"),
            b"CNS1" => lines!("CNS1"),
            b"Japan1" => lines!("Japan1"),
            b"Korea1" => lines!("Korea1"),
            b"KR" => lines!("KR"),
            _ => None,
        }
        .map(Self)
    }
    pub fn text(self, cid: u16) -> Option<&'static str> {
        self.0
            .get(usize::from(cid))
            .copied()
            .filter(|s| !s.is_empty())
    }
}
