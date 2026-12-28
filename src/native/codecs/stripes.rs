//! JPEG secuencial repartido entre hilos. Un intervalo entre dos marcas de
//! reinicio no depende de los anteriores, así que cada hilo recibe un JPEG con
//! los suyos y la misma cabecera. Si no hay marcas, `entropy` separa las filas.
//! Si algo no es regular, se usa la lectura de un solo hilo.
use super::super::{Cancel, Error, Result};
use super::entropy;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use zune_jpeg::{
    JpegDecoder, ScanlineReadStatus,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

/// Píxeles que justifican otro hilo.
const GRAIN: usize = 1 << 17;
/// Muestras que se descodifican antes de entregarlas.
const WINDOW: usize = 16 << 20;

pub(super) struct Stripes<'a> {
    head: Cow<'a, [u8]>,
    /// Dónde guarda la cabecera la altura.
    height: usize,
    /// Datos entre dos marcas.
    parts: Vec<Cow<'a, [u8]>>,
    size: [usize; 2],
    /// Filas de píxeles de una MCU, y MCU e intervalos de cada unidad.
    mcu: usize,
    rows: usize,
    count: usize,
    /// El color de una MCU depende de las filas vecinas.
    blended: bool,
    space: ColorSpace,
}

fn word(bytes: &[u8]) -> Option<usize> {
    let bytes = bytes.first_chunk::<2>()?;
    Some(usize::from(u16::from_be_bytes(*bytes)))
}
/// Lo que la cabecera dice del único barrido de la imagen.
pub(super) struct Layout<'a> {
    height: usize,
    /// Dónde empieza el segmento SOS y dónde los datos comprimidos.
    pub scan: usize,
    pub data: usize,
    interval: usize,
    /// Bloques de una MCU en cada eje.
    factors: [usize; 2],
    /// Bloques de cada componente en una MCU y sus tablas de DC y AC.
    pub components: Vec<(usize, [usize; 2])>,
    /// Tablas Huffman de DC y de AC, con sus dieciséis cuentas delante.
    pub tables: [[Option<&'a [u8]>; 4]; 2],
}
impl<'a> Layout<'a> {
    fn new(source: &'a [u8], size: [usize; 2]) -> Option<Self> {
        source.strip_prefix(&[0xff, 0xd8])?;
        let mut at = 2;
        let mut frame = None;
        let mut interval = 0;
        let mut tables = [[None; 4]; 2];
        let scan = loop {
            let [0xff, marker, length @ ..] = source.get(at..)? else {
                return None;
            };
            let length = word(length)?;
            let mut body = source.get(at + 4..at + 2 + length)?;
            match marker {
                0xc0 | 0xc1 if frame.is_none() => frame = Some((at + 5, body)),
                0xc4 => {
                    while let [kind, rest @ ..] = body {
                        let counts = rest.first_chunk::<16>()?;
                        let count = counts.iter().map(|&n| usize::from(n)).sum::<usize>();
                        let (table, tail) = rest.split_at_checked(16 + count)?;
                        let class = tables.get_mut(usize::from(kind >> 4))?;
                        *class.get_mut(usize::from(kind & 15))? = Some(table);
                        body = tail;
                    }
                }
                0xdd => interval = word(body)?,
                0xdb | 0xe0..=0xef | 0xfe => {}
                0xda => break body,
                _ => return None,
            }
            at += 2 + length;
        };
        let (height, frame) = frame?;
        let [8, _, _, _, _, count, list @ ..] = frame else {
            return None;
        };
        // Todos los componentes van en el mismo barrido.
        let [n, picks @ .., 0, 63, 0] = scan else {
            return None;
        };
        if n != count
            || [word(&frame[3..])?, word(&frame[1..])?] != size
            || list.len() != 3 * usize::from(*count)
            || picks.len() != 2 * usize::from(*count)
        {
            return None;
        }
        let mut factors = [1; 2];
        let mut components = Vec::new();
        for (component, pick) in list.as_chunks::<3>().0.iter().zip(picks.as_chunks::<2>().0) {
            if component[0] != pick[0] {
                return None;
            }
            let own = [component[1] >> 4, component[1] & 15].map(usize::from);
            if own.contains(&0) || own.iter().any(|&n| n > 4) {
                return None;
            }
            // Un componente solo no se entrelaza y su MCU es un bloque.
            let own = if *count == 1 { [1; 2] } else { own };
            factors = [factors[0].max(own[0]), factors[1].max(own[1])];
            let tables = [pick[1] >> 4, pick[1] & 15].map(usize::from);
            components.push((own[0] * own[1], tables));
        }
        Some(Self {
            height,
            scan: at,
            data: at + 2 + word(&source[at + 2..])?,
            interval,
            factors,
            components,
            tables,
        })
    }
}

impl<'a> Stripes<'a> {
    /// `space` es el color que se quiere obtener.
    pub fn new(
        source: &'a [u8],
        size @ [w, h]: [usize; 2],
        space: ColorSpace,
        workers: usize,
    ) -> Option<Self> {
        Self::with(source, size, space, workers.min(w * h / GRAIN))
    }
    fn with(
        source: &'a [u8],
        size @ [w, h]: [usize; 2],
        space: ColorSpace,
        lanes: usize,
    ) -> Option<Self> {
        let layout = Layout::new(source, size)?;
        let [across, down] = layout.factors;
        let line = w.div_ceil(8 * across);
        let mcu = 8 * down;
        let lines = h.div_ceil(mcu);
        let mut stripes = Self {
            head: source[..layout.data].into(),
            height: layout.height,
            parts: Vec::new(),
            size,
            mcu,
            rows: 1,
            count: 1,
            blended: down > 1,
            space,
        };
        let interval = layout.interval;
        if interval == 0 {
            let (head, parts) = entropy::split(source, &layout, [line, lines], lanes)?;
            stripes.head = head.into();
            stripes.parts = parts.into_iter().map(Cow::Owned).collect();
            return Some(stripes);
        }
        if interval.is_multiple_of(line) {
            stripes.rows = interval / line;
        } else if line.is_multiple_of(interval) {
            stripes.count = line / interval;
        } else {
            return None;
        }
        let expected = (line * lines).div_ceil(interval);
        let mut data = &source[layout.data..];
        let mut from = 0;
        loop {
            from += data.get(from..)?.iter().position(|&b| b == 0xff)?;
            match *data.get(from + 1)? {
                0 => from += 2,
                marker => {
                    let parts = &mut stripes.parts;
                    parts.push(data[..from].into());
                    data = &data[from + 2..];
                    from = 0;
                    if marker == 0xd9 {
                        break;
                    }
                    if usize::from(marker) != 0xd0 + (parts.len() - 1) % 8
                        || parts.len() == expected
                    {
                        return None;
                    }
                }
            }
        }
        (stripes.parts.len() == expected).then_some(stripes)
    }
    fn units(&self) -> usize {
        self.parts.len().div_ceil(self.count)
    }
    /// Primera fila de píxeles que resuelve quien empieza en `unit`. La primera
    /// MCU la termina quien va delante, que conoce el color de ambos lados.
    fn top(&self, unit: usize) -> usize {
        let shift = if self.blended { self.mcu } else { 0 };
        let row = unit * self.rows * self.mcu + shift;
        if unit == 0 { 0 } else { row.min(self.size[1]) }
    }
    /// Descodifica las filas de `units` en `out`.
    fn read(&self, units: Range<usize>, out: &mut [u8], stop: &Cancel) -> Option<()> {
        let [w, h] = self.size;
        let stride = w * self.space.num_components();
        let start = units.start * self.rows * self.mcu;
        // Para cerrar la última fila hace falta la siguiente.
        let extra = if self.blended {
            2usize.div_ceil(self.rows)
        } else {
            0
        };
        let end = (units.end + extra).min(self.units());
        let height = h.min(end * self.rows * self.mcu) - start;
        let parts = &self.parts[units.start * self.count..self.parts.len().min(end * self.count)];
        let length = parts.iter().map(|p| p.len() + 2).sum::<usize>();
        let mut data = Vec::with_capacity(self.head.len() + length);
        data.extend_from_slice(&self.head);
        data[self.height..self.height + 2].copy_from_slice(&(height as u16).to_be_bytes());
        for (i, part) in parts.iter().enumerate() {
            data.extend_from_slice(part);
            let last = i + 1 == parts.len();
            data.extend([0xff, if last { 0xd9 } else { 0xd0 + i as u8 % 8 }]);
        }
        // Un intervalo dañado se deja al descodificador completo.
        let options = DecoderOptions::default()
            .set_strict_mode(true)
            .set_max_width(w)
            .set_max_height(h)
            .jpeg_set_out_colorspace(self.space);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(&data[..]), options);
        let check = stop.clone();
        decoder.set_cancel(move || check());
        let mut scan = decoder.scanline_output();
        scan.start().ok()?;
        if scan.output_row_bytes() != Some(stride) {
            return None;
        }
        let mut skip = self.top(units.start) - start;
        while skip > 0 {
            match scan.skip_scanlines(skip) {
                Ok(ScanlineReadStatus::RowsProcessed { rows }) if rows > 0 => skip -= rows,
                _ => return None,
            }
        }
        let mut filled = 0;
        while filled < out.len() {
            match scan.read_scanlines(&mut out[filled..], stride) {
                Ok(ScanlineReadStatus::RowsProcessed { rows }) if rows > 0 => {
                    filled += rows * stride
                }
                _ => return None,
            }
        }
        Some(())
    }
    /// Entrega todas las filas en orden, por ventanas. `false` indica que hay
    /// que descartarlas y leer la imagen de otra forma.
    pub fn run(
        &self,
        workers: usize,
        stop: &Cancel,
        accept: impl FnMut(Vec<u8>) -> Result<Vec<u8>>,
    ) -> Result<bool> {
        let [w, h] = self.size;
        match workers.min(w * h / GRAIN).min(self.units()) {
            0 | 1 => Ok(false),
            lanes => self.divide(lanes, stop, accept),
        }
    }
    fn divide(
        &self,
        lanes: usize,
        stop: &Cancel,
        mut accept: impl FnMut(Vec<u8>) -> Result<Vec<u8>>,
    ) -> Result<bool> {
        let [w, h] = self.size;
        let stride = w * self.space.num_components();
        let units = self.units();
        let tall = self.rows * self.mcu;
        let window = (WINDOW / (tall * stride)).max(lanes).min(units);
        // Los núcleos pueden ser desiguales. Con trozos menores que un puesto,
        // el más lento no hace esperar tanto a los demás.
        let least = (8usize).div_ceil(self.rows);
        let grain = window.div_ceil(2 * lanes).max(least);
        let mut buffer = Vec::new();
        for first in (0..units).step_by(window) {
            let last = (first + window).min(units);
            let limit = |unit: usize| if unit == units { h } else { self.top(unit) };
            let length = (limit(last) - limit(first)) * stride;
            if buffer.len() < length {
                buffer =
                    centollo_raster::zeroed(length).map_err(|_| Error::Limit("códec de imagen"))?;
            }
            buffer.truncate(length);
            let mut work = Vec::new();
            let mut rest = &mut buffer[..];
            for start in (first..last).step_by(grain) {
                let end = (start + grain).min(last);
                let rows = limit(end) - limit(start);
                let (part, tail) = rest.split_at_mut(rows * stride);
                rest = tail;
                work.push((start..end, part));
            }
            let lanes = lanes.min(work.len());
            let work = Mutex::new(work.into_iter());
            let failed = AtomicBool::new(false);
            let run = || {
                while !failed.load(Relaxed) {
                    let next = work.lock().ok().and_then(|mut work| work.next());
                    let Some((units, out)) = next else { break };
                    if self.read(units, out, stop).is_none() {
                        failed.store(true, Relaxed);
                    }
                }
            };
            std::thread::scope(|scope| {
                for _ in 1..lanes {
                    let _ = std::thread::Builder::new().spawn_scoped(scope, run);
                }
                run();
            });
            if stop() {
                return Err(Error::Cancelled);
            }
            if failed.into_inner() {
                return Ok(false);
            }
            buffer = accept(buffer)?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(data: &[u8], space: ColorSpace) -> Vec<u8> {
        let options = DecoderOptions::default().jpeg_set_out_colorspace(space);
        JpegDecoder::new_with_options(ZCursor::new(data), options)
            .decode()
            .unwrap()
    }
    const SAMPLES: [(&[u8], ColorSpace); 4] = [
        (
            include_bytes!("../../../tests/data/restart-420.jpg"),
            ColorSpace::RGB,
        ),
        (
            include_bytes!("../../../tests/data/restart-420-tall.jpg"),
            ColorSpace::RGB,
        ),
        (
            include_bytes!("../../../tests/data/restart-444.jpg"),
            ColorSpace::RGB,
        ),
        (
            include_bytes!("../../../tests/data/restart-gray.jpg"),
            ColorSpace::Luma,
        ),
    ];
    const SIZE: [usize; 2] = [150, 203];
    const PLAIN: [(&[u8], ColorSpace); 4] = [
        (
            include_bytes!("../../../tests/data/plain-420.jpg"),
            ColorSpace::RGB,
        ),
        (
            include_bytes!("../../../tests/data/plain-422.jpg"),
            ColorSpace::RGB,
        ),
        (
            include_bytes!("../../../tests/data/plain-gray.jpg"),
            ColorSpace::Luma,
        ),
        (
            include_bytes!("../../../tests/data/plain-cmyk.jpg"),
            ColorSpace::CMYK,
        ),
    ];

    #[test]
    fn rows_found_without_marks_match_the_whole_image() {
        let stop: Cancel = std::sync::Arc::new(|| false);
        for (n, (data, space)) in PLAIN.into_iter().enumerate() {
            let expected = whole(data, space);
            let mut found = 0;
            for lanes in 3..=9 {
                // Un tramo muy corto puede no llegar a coincidir.
                let Some(stripes) = Stripes::with(data, [330, 278], space, lanes) else {
                    continue;
                };
                found += 1;
                let mut actual = Vec::<u8>::new();
                let accept = |rows: Vec<u8>| {
                    actual.extend(&rows);
                    Ok(rows)
                };
                assert!(stripes.divide(lanes, &stop, accept).unwrap());
                assert!(actual == expected, "{n} {lanes}");
            }
            assert!(found >= 4, "{n} {found}");
        }
    }
    #[test]
    fn damaged_rows_are_rejected_or_equal() {
        let stop: Cancel = std::sync::Arc::new(|| false);
        let (data, space) = PLAIN[0];
        let start = data.windows(2).position(|w| w == [0xff, 0xda]).unwrap() + 14;
        let mut accepted = 0;
        for i in 0..200 {
            let mut data = data.to_vec();
            let at = start + i * (data.len() - start - 2) / 200;
            data[at] ^= 1 << (i % 8);
            let Some(stripes) = Stripes::with(&data, [330, 278], space, 5) else {
                continue;
            };
            let mut actual = vec![0; 330 * 278 * 3];
            if stripes
                .read(0..stripes.units(), &mut actual, &stop)
                .is_some()
            {
                accepted += 1;
                assert!(actual == whole(&data, space), "{i}");
            }
        }
        assert!(accepted > 0);
    }
    #[test]
    fn any_split_matches_the_whole_image() {
        let stop: Cancel = std::sync::Arc::new(|| false);
        for (data, space) in SAMPLES {
            let expected = whole(data, space);
            let stripes = Stripes::new(data, SIZE, space, 1).unwrap();
            let units = stripes.units();
            let stride = SIZE[0] * space.num_components();
            for grain in 1..=units {
                let mut actual = Vec::new();
                for start in (0..units).step_by(grain) {
                    let end = (start + grain).min(units);
                    let bottom = if end == units {
                        SIZE[1]
                    } else {
                        stripes.top(end)
                    };
                    let mut out = vec![0; (bottom - stripes.top(start)) * stride];
                    stripes.read(start..end, &mut out, &stop).unwrap();
                    actual.extend(out);
                }
                assert!(actual == expected, "{space:?} {grain}");
            }
        }
    }
    #[test]
    fn irregular_data_goes_to_the_whole_decoder() {
        for (data, space) in SAMPLES {
            let marks: Vec<_> = (0..data.len() - 1)
                .filter(|&i| data[i] == 0xff && (0xd0..0xd8).contains(&data[i + 1]))
                .collect();
            assert!(marks.len() > 2);
            let reject = |data: &[u8]| assert!(Stripes::new(data, SIZE, space, 1).is_none());
            // Sin una marca, con dos cambiadas, cortado, sin final y de otro tamaño.
            let mut missing = data.to_vec();
            missing.drain(marks[1]..marks[1] + 2);
            reject(&missing);
            let mut swapped = data.to_vec();
            swapped.swap(marks[0] + 1, marks[1] + 1);
            reject(&swapped);
            reject(&data[..marks[2]]);
            reject(&data[..data.len() - 2]);
            assert!(Stripes::new(data, [150, 204], space, 1).is_none());
        }
    }
}
