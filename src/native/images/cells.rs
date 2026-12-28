//! Reduce una imagen por áreas y convierte su color, por bandas de filas y en
//! varios hilos. Cada píxel de salida es la media exacta de las muestras que
//! cubre, redondeada una sola vez.
use super::*;

/// Muestras que justifican otro hilo.
const GRAIN: usize = 1 << 17;
/// Bytes que se juntan antes de repartirlos.
const BLOCK: usize = 4 << 20;
/// Filas que caben en una suma de 16 bits.
const LINES: usize = 257;

/// De las muestras medias al color que representan.
#[derive(Clone, Copy)]
pub(super) struct Reading<'a> {
    /// Ancho y alto de la imagen y de la salida.
    pub size: [usize; 4],
    pub channels: usize,
    /// Bits de cada muestra en las filas que llegan.
    pub bits: usize,
    pub palette: Option<&'a [[u8; 3]]>,
    pub space: Option<&'a Space>,
    #[cfg(feature = "icc")]
    pub profile: Option<&'a icc::Conversion>,
    pub ranges: &'a [[f64; 2]; INKS],
    /// Rango de cada componente que no se pinta.
    pub transparent: Option<&'a [[usize; 2]; INKS]>,
}
/// Lo que hace `Decode` con cada muestra.
#[derive(Clone, Copy, PartialEq)]
enum Scale {
    Same,
    Inverse,
    Other,
}
struct Lane {
    /// Suma de cada columna en las últimas `lines` filas.
    columns: Vec<u16>,
    lines: usize,
    totals: Vec<u64>,
    /// Muestras visibles de cada celda, si algún color es transparente.
    kept: Vec<u64>,
    /// Filas que lleva la celda abierta.
    rows: usize,
    samples: Vec<u8>,
    colors: Vec<u8>,
    hidden: Vec<bool>,
    values: Vec<u8>,
    tones: Option<Tones>,
    #[cfg(feature = "icc")]
    profile: Option<icc::Conversion>,
}
pub(super) struct Cells<'a> {
    reading: Reading<'a>,
    scale: Scale,
    /// Componentes que se suman por muestra: los de la imagen o los de su paleta.
    depth: usize,
    /// Bytes de cada fila que llega.
    stride: usize,
    /// Columna donde acaba cada celda.
    ends: Vec<usize>,
    /// Fila donde empieza cada celda, y el final de la última.
    tops: Vec<usize>,
    /// Columnas de la menor y la mayor celda. Las de los extremos aparte.
    inner: [usize; 2],
    widest: usize,
    lanes: Vec<Lane>,
    block: Vec<u8>,
    /// Filas leídas y primera fila de salida sin cerrar.
    rows: usize,
    next: usize,
    pixels: Vec<[u8; 4]>,
    cancelled: &'a super::super::Cancel,
}

fn boundary(x: usize, n: usize, total: usize) -> usize {
    (x as u64 * n as u64 / total as u64) as usize
}
/// Los ocho píxeles de cada byte de una imagen de un bit.
static BITS: [[u8; 8]; 256] = {
    let mut table = [[0; 8]; 256];
    let mut i = 0;
    while i < 2048 {
        table[i / 8][i % 8] = if ((i / 8) >> (7 - i % 8)) & 1 == 1 {
            255
        } else {
            0
        };
        i += 1;
    }
    table
};

/// Ocho sumas parciales en el mismo orden de lectura que las muestras.
static PREFIX: [u64; 256] = {
    let mut table = [0; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut counts = [0; 8];
        let mut x = 0;
        while x < 8 {
            counts[x] = (i >> (7 - x)).count_ones() as u8;
            x += 1;
        }
        table[i] = u64::from_ne_bytes(counts);
        i += 1;
    }
    table
};

/// Lado de la mayor celda monocroma que se resuelve con una tabla. Las del borde
/// de la imagen pueden ser la mitad mayores que las demás.
const MONO: usize = 12;
const AREA: usize = MONO * MONO;
/// Media redondeada de una celda monocroma de hasta `AREA` muestras.
static GRAY: [[u8; AREA + 1]; AREA + 1] = {
    let mut table = [[0; AREA + 1]; AREA + 1];
    let mut area = 1;
    while area <= AREA {
        let mut n = 0;
        while n <= area {
            table[area][n] = ((255 * n + area / 2) / area) as u8;
            n += 1;
        }
        area += 1;
    }
    table
};

impl<'a> Cells<'a> {
    pub fn new(
        reading: Reading<'a>,
        (workers, limit): (usize, usize),
        cancelled: &'a super::super::Cancel,
    ) -> Result<Self> {
        let [w, h, tw, th] = reading.size;
        let depth = match reading.palette {
            Some(_) => 3,
            None => reading.channels,
        };
        let scale = |k: usize| match reading.ranges[k] {
            [0., 1.] => Scale::Same,
            [1., 0.] => Scale::Inverse,
            _ => Scale::Other,
        };
        let first = scale(0);
        let even = (1..depth).all(|k| scale(k) == first);
        let pixels = centollo_raster::zeroed(tw * th).map_err(|_| Error::Limit("imagen"))?;
        let lane = Lane {
            columns: vec![0; w * depth],
            lines: 0,
            totals: vec![0; tw * depth],
            kept: vec![0; reading.transparent.map_or(0, |_| tw)],
            rows: 0,
            samples: Vec::new(),
            colors: Vec::new(),
            hidden: Vec::new(),
            values: Vec::new(),
            tones: reading.space.map(Tones::new),
            #[cfg(feature = "icc")]
            profile: reading.profile.cloned(),
        };
        // Cada hilo guarda unas pocas filas. Que no se note en las muy largas.
        let cost = w * (3 * depth + reading.channels) + tw * depth * 12;
        let count = workers.clamp(1, 16).min((limit / 8 / cost).max(1));
        let mut lanes = Vec::with_capacity(count);
        lanes.push(lane);
        Ok(Self {
            scale: if even { first } else { Scale::Other },
            depth,
            stride: (w * reading.channels * reading.bits).div_ceil(8),
            ends: (1..=tw).map(|x| boundary(x, w, tw)).collect(),
            tops: (0..=th).map(|y| boundary(y, h, th)).collect(),
            inner: [w / tw, w.div_ceil(tw)],
            widest: w.div_ceil(tw),
            lanes,
            block: Vec::new(),
            rows: 0,
            next: 0,
            pixels,
            cancelled,
            reading,
        })
    }
    /// Reparte las muestras por estos cortes en vez de a partes iguales. Son
    /// tantas celdas como las pedidas y ninguna está vacía.
    pub fn along(mut self, [mut columns, lines]: [Vec<usize>; 2]) -> Self {
        let widths = |cuts: &[usize]| {
            let widths = cuts.windows(2).map(|c| c[1] - c[0]);
            widths.fold([usize::MAX, 0], |[a, b], n| [a.min(n), b.max(n)])
        };
        let all = widths(&columns);
        self.widest = all[1];
        self.inner = match columns.len() {
            n @ 4.. => widths(&columns[1..n - 1]),
            _ => all,
        };
        columns.remove(0);
        self.ends = columns;
        self.tops = lines;
        self
    }
    /// Recibe un trozo cualquiera de las muestras.
    pub fn push(&mut self, mut part: &[u8]) -> centollo_syntax::Result<()> {
        // Un códec puede entregar toda la imagen de una vez. Procesar
        // esas filas directamente evita duplicar el bloque en memoria.
        if self.rows == 0
            && self.block.is_empty()
            && self.stride.checked_mul(self.reading.size[1]) == Some(part.len())
        {
            return self.run(part);
        }
        let target = (BLOCK / self.stride).max(1) * self.stride;
        while !part.is_empty() {
            if self.block.is_empty() && part.len() >= target {
                let whole = part.len() / self.stride * self.stride;
                self.run(&part[..whole])?;
                part = &part[whole..];
                continue;
            }
            let n = (target - self.block.len()).min(part.len());
            self.block.extend_from_slice(&part[..n]);
            part = &part[n..];
            if self.block.len() == target {
                self.flush()?;
            }
        }
        Ok(())
    }
    fn flush(&mut self) -> centollo_syntax::Result<()> {
        let mut block = std::mem::take(&mut self.block);
        let whole = block.len() / self.stride * self.stride;
        self.run(&block[..whole])?;
        block.drain(..whole);
        self.block = block;
        Ok(())
    }
    /// La imagen, si han llegado justo sus filas.
    pub fn finish(mut self) -> Result<Vec<[u8; 4]>> {
        self.flush()?;
        if self.rows != self.reading.size[1] || !self.block.is_empty() {
            return Err(Error::Pdf("datos de imagen incompletos"));
        }
        Ok(self.pixels)
    }
    /// Suma filas enteras y cierra las de salida que completan.
    pub(super) fn run(&mut self, data: &[u8]) -> centollo_syntax::Result<()> {
        let [w, h, tw, _] = self.reading.size;
        if (self.cancelled)() {
            return Err(Syntax::Limit("cancelación"));
        }
        let (start, end) = (self.rows, self.rows + data.len() / self.stride);
        if start == end {
            return Ok(());
        }
        if end > h {
            return Err(Syntax::Invalid("exceso de filas"));
        }
        let top = |y: usize| self.tops[y];
        let first = self.next;
        // Primera fila de salida que empieza donde acaban estos datos o después.
        let stop = self.tops.partition_point(|&row| row < end);
        let partial = top(stop) > end;
        let work = (end - start) * w * self.reading.channels;
        let tasks = (work / GRAIN)
            .min(self.lanes.capacity())
            .min(stop - first)
            .max(1);
        while self.lanes.len() < tasks {
            let lane = self.lanes[0].fresh();
            self.lanes.push(lane);
        }
        let mut lanes = std::mem::take(&mut self.lanes);
        let mut pixels = std::mem::take(&mut self.pixels);
        let grain = (stop - first).div_ceil(tasks);
        // Cerca del tamaño original, las celdas de hasta 2 × 2 pueden
        // pintarse sin sumas intermedias. Una paleta ya entrega RGB.
        let plain = self.reading.transparent.is_none()
            && self.reading.space.is_none()
            && self.scale != Scale::Other
            && (self.reading.palette.is_none() || self.scale == Scale::Same);
        #[cfg(feature = "icc")]
        let plain = plain && self.reading.profile.is_none();
        let mono = plain && self.reading.bits == 1 && self.depth == 1;
        let direct = (mono || (plain && self.reading.bits == 8))
            && matches!(self.depth, 1 | 3)
            && self.inner[1] <= 2;
        let band = |first: usize, lane: &mut Lane, dst: &mut [[u8; 4]]| {
            let mut row = top(first).max(start);
            for (i, line) in dst.chunks_exact_mut(tw).enumerate() {
                if (self.cancelled)() {
                    return Err(Syntax::Limit("cancelación"));
                }
                let bottom = top(first + i + 1);
                // Una foto CMYK o ICC al tamaño original ya contiene los
                // valores de entrada del perfil. Evitar la suma por celda.
                #[cfg(feature = "icc")]
                if w == tw
                    && h == self.reading.size[3]
                    && self.reading.bits == 8
                    && self.reading.transparent.is_none()
                    && self.scale != Scale::Other
                    && let Some(profile) = &mut lane.profile
                {
                    let at = (row - start) * self.stride;
                    let values = &data[at..at + self.stride];
                    let input = if self.scale == Scale::Inverse {
                        lane.values.clear();
                        lane.values.extend(values.iter().map(|v| !v));
                        lane.values.as_slice()
                    } else {
                        values
                    };
                    profile.convert(input, line)?;
                    for p in line {
                        p[3] = 255;
                    }
                    row = bottom;
                    continue;
                }
                if direct
                    && lane.rows == 0
                    && bottom <= end
                    && (bottom == row + 1 || (!mono && bottom == row + 2))
                {
                    let at = (row - start) * self.stride;
                    let src = &data[at..at + self.stride];
                    if self.reading.bits == 1 {
                        expand(src, 1, &mut lane.samples, w);
                        self.direct_row(&lane.samples, line);
                        self.outer([&lane.samples; 2], line);
                    } else {
                        let last = (bottom - 1 - start) * self.stride;
                        let last = &data[last..last + self.stride];
                        if bottom == row + 1 && self.reading.palette.is_none() {
                            self.direct_row(src, line);
                        } else {
                            self.small_cells(src, last, line);
                        }
                        self.outer([src, last], line);
                    }
                    row = bottom;
                    continue;
                }
                // Una celda de este tamaño cabe en el contador de un byte.
                // Si la banda la corta, conservar la suma general entre llamadas.
                let small = self.widest <= MONO && bottom - row <= MONO;
                if mono && small && lane.rows == 0 && bottom <= end {
                    let at = (row - start) * self.stride;
                    let rows = bottom - row;
                    let src = &data[at..at + rows * self.stride];
                    self.mono_row(src, rows, &mut lane.samples, line);
                    row = bottom;
                    continue;
                }
                while row < bottom.min(end) {
                    let at = (row - start) * self.stride;
                    self.add(lane, &data[at..at + self.stride], bottom - row == 1);
                    row += 1;
                }
                if bottom <= end {
                    self.close(lane, line)?;
                }
            }
            Ok(())
        };
        let mut work = lanes
            .iter_mut()
            .zip(pixels[first * tw..stop * tw].chunks_mut(grain * tw))
            .enumerate();
        let used = (stop - first).div_ceil(grain);
        let head = work.next();
        let result = std::thread::scope(|scope| {
            let band = &band;
            let mut jobs = Vec::with_capacity(used - 1);
            for (i, (lane, dst)) in work {
                jobs.push(scope.spawn(move || band(first + i * grain, lane, dst)));
            }
            let mut result = head.map_or(Ok(()), |(_, (lane, dst))| band(first, lane, dst));
            for job in jobs {
                match job.join() {
                    Ok(done) => result = result.and(done),
                    Err(e) => std::panic::resume_unwind(e),
                }
            }
            result
        });
        // Solo la última banda acaba en mitad de una celda. La primera la
        // continúa con las siguientes filas.
        if partial {
            lanes.swap(0, used - 1);
        }
        self.lanes = lanes;
        self.pixels = pixels;
        self.rows = end;
        self.next = stop - usize::from(partial);
        result
    }
    /// Celdas de una o dos filas y columnas. Duplicar el extremo si
    /// coincide con el inicio conserva la media con un solo redondeo.
    fn small_cells(&self, a: &[u8], b: &[u8], dst: &mut [[u8; 4]]) {
        let invert = if self.scale == Scale::Inverse { 255 } else { 0 };
        if let Some(table) = self.reading.palette {
            self.four(dst, |x| (table[a[x] as usize], table[b[x] as usize]));
        } else if self.depth == 3 {
            let (a, b) = (a.as_chunks::<3>().0, b.as_chunks::<3>().0);
            self.four(dst, |x| {
                (a[x].map(|v| v ^ invert), b[x].map(|v| v ^ invert))
            });
        } else {
            self.four(dst, |x| ([a[x] ^ invert; 3], [b[x] ^ invert; 3]));
        }
    }

    fn four(&self, dst: &mut [[u8; 4]], pair: impl Fn(usize) -> ([u8; 3], [u8; 3])) {
        let mut start = 0;
        for (p, &end) in dst.iter_mut().zip(&self.ends) {
            let (a, b) = pair(start);
            let (c, d) = pair(end - 1);
            for k in 0..3 {
                p[k] = ((u16::from(a[k]) + u16::from(b[k]) + u16::from(c[k]) + u16::from(d[k]) + 2)
                    >> 2) as u8;
            }
            p[3] = 255;
            start = end;
        }
    }

    /// Las celdas de los extremos pueden tener una columna más que las otras.
    /// Con una sola fila las dos de `rows` son la misma.
    fn outer(&self, rows: [&[u8]; 2], dst: &mut [[u8; 4]]) {
        if self.widest <= 2 {
            return;
        }
        let invert = if self.scale == Scale::Inverse { 255 } else { 0 };
        for x in [0, dst.len() - 1] {
            let start = if x == 0 { 0 } else { self.ends[x - 1] };
            let columns = start..self.ends[x];
            let count = 2 * columns.len();
            for k in 0..3 {
                let sample = |row: &[u8], i: usize| match self.reading.palette {
                    Some(table) => table[usize::from(row[i])][k],
                    None if self.depth == 3 => row[3 * i + k] ^ invert,
                    None => row[i] ^ invert,
                };
                let both = |i| rows.map(|row| usize::from(sample(row, i)));
                let sum: usize = columns.clone().flat_map(both).sum();
                dst[x][k] = ((sum + count / 2) / count) as u8;
            }
        }
    }
    fn direct_row(&self, src: &[u8], dst: &mut [[u8; 4]]) {
        let invert = if self.scale == Scale::Inverse { 255 } else { 0 };
        if self.depth == 3 && src.len() == dst.len() * 3 {
            for (p, &[r, g, b]) in dst.iter_mut().zip(src.as_chunks::<3>().0) {
                *p = [r ^ invert, g ^ invert, b ^ invert, 255];
            }
        } else if self.depth == 3 {
            let pixels = src.as_chunks::<3>().0;
            let mut start = 0;
            for (p, &end) in dst.iter_mut().zip(&self.ends) {
                let (a, b) = (pixels[start], pixels[end - 1]);
                for k in 0..3 {
                    p[k] = ((u16::from(a[k] ^ invert) + u16::from(b[k] ^ invert) + 1) >> 1) as u8;
                }
                p[3] = 255;
                start = end;
            }
        } else if src.len() == dst.len() {
            for (p, &v) in dst.iter_mut().zip(src) {
                let gray = v ^ invert;
                *p = [gray, gray, gray, 255];
            }
        } else {
            // Una o dos columnas. Para una, ambos extremos son la misma
            // muestra. Invertir antes de redondear respeta Decode [1 0].
            let mut start = 0;
            for (p, &end) in dst.iter_mut().zip(&self.ends) {
                let a = u16::from(src[start] ^ invert);
                let b = u16::from(src[end - 1] ^ invert);
                let gray = ((a + b + 1) >> 1) as u8;
                *p = [gray, gray, gray, 255];
                start = end;
            }
        }
    }
    fn mono_row(&self, src: &[u8], rows: usize, sums: &mut Vec<u8>, dst: &mut [[u8; 4]]) {
        let invert = if self.scale == Scale::Inverse { 255 } else { 0 };
        sums.resize(self.stride * 8, 0);
        let mut base = 0u8;
        for (x, group) in sums.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            // Cada byte de la palabra cuenta los unos hasta esa columna.
            // Doce filas suman como máximo 96, sin acarreo entre columnas.
            let mut prefix = 0u64;
            for row in src.chunks_exact(self.stride) {
                prefix += PREFIX[usize::from(row[x] ^ invert)];
            }
            *group = prefix.to_ne_bytes().map(|n| base.wrapping_add(n));
            base = group[7];
        }
        let mut start = 0;
        let mut before = 0;
        for (p, &end) in dst.iter_mut().zip(&self.ends) {
            // La resta módulo 256 es exacta aunque el acumulado dé la vuelta.
            let after = sums[end - 1];
            let ones = after.wrapping_sub(before);
            let area = (end - start) * rows;
            let v = GRAY[area][usize::from(ones)];
            *p = [v, v, v, 255];
            before = after;
            start = end;
        }
    }
    fn add(&self, lane: &mut Lane, row: &[u8], last: bool) {
        lane.rows += 1;
        let Lane {
            samples, colors, ..
        } = lane;
        let mut source = row;
        if self.reading.bits != 8 {
            expand(row, self.reading.bits, samples, self.stride_samples());
            source = samples;
        }
        if let Some(bounds) = self.reading.transparent {
            if self.reading.bits == 16 {
                let n = self.reading.channels;
                lane.hidden.clear();
                lane.hidden.extend(row.chunks_exact(2 * n).map(|p| {
                    let mut p = p.as_chunks::<2>().0.iter().zip(bounds);
                    p.all(|(v, [lo, hi])| {
                        (*lo..=*hi).contains(&usize::from(u16::from_be_bytes(*v)))
                    })
                }));
            }
            let hidden = (self.reading.bits == 16).then_some(&lane.hidden[..]);
            self.add_visible(source, hidden, bounds, &mut lane.totals, &mut lane.kept);
            return;
        }
        if let Some(palette) = self.reading.palette {
            // Una paleta tiene siempre los 256 colores que admite un byte.
            let palette: &[_; 256] = palette.try_into().unwrap_or(&[[0; 3]; 256]);
            colors.resize(source.len() * 3, 0);
            for (color, &v) in colors.as_chunks_mut::<3>().0.iter_mut().zip(source) {
                *color = palette[usize::from(v)];
            }
            source = colors;
        }
        // Una fila sola no necesita pasar por las sumas de columnas.
        if last && lane.rows == 1 {
            let [w, _, tw, _] = self.reading.size;
            if w == tw {
                lane.values.clear();
                lane.values.extend_from_slice(source);
            } else {
                self.fold(source, &mut lane.totals);
            }
            return;
        }
        for (sum, &v) in lane.columns.iter_mut().zip(source) {
            *sum += u16::from(v);
        }
        lane.lines += 1;
        if lane.lines == LINES {
            self.gather(lane);
        }
    }
    fn stride_samples(&self) -> usize {
        self.reading.size[0] * self.reading.channels
    }
    /// Pasa las sumas de las columnas a sus celdas.
    fn gather(&self, lane: &mut Lane) {
        if lane.lines > 0 {
            self.fold(&lane.columns, &mut lane.totals);
            lane.columns.fill(0);
            lane.lines = 0;
        }
    }
    fn fold<T: Copy + Into<u32>>(&self, source: &[T], totals: &mut [u64]) {
        match self.depth {
            1 => fold::<1, T>(source, &self.ends, totals),
            3 => fold::<3, T>(source, &self.ends, totals),
            4 => fold::<4, T>(source, &self.ends, totals),
            n => {
                let mut start = 0;
                for (sums, &end) in totals.chunks_exact_mut(n).zip(&self.ends) {
                    for sample in source[start * n..end * n].chunks_exact(n) {
                        for (sum, &v) in sums.iter_mut().zip(sample) {
                            *sum += u64::from(v.into());
                        }
                    }
                    start = end;
                }
            }
        }
    }
    /// Solo cuentan las muestras que no son transparentes.
    fn add_visible(
        &self,
        source: &[u8],
        hidden: Option<&[bool]>,
        bounds: &[[usize; 2]; INKS],
        totals: &mut [u64],
        kept: &mut [u64],
    ) {
        let n = self.reading.channels;
        let mut start = 0;
        let cells = totals.chunks_exact_mut(self.depth).zip(kept);
        for ((sums, kept), &end) in cells.zip(&self.ends) {
            for (i, p) in source[start * n..end * n].chunks_exact(n).enumerate() {
                let skip = match hidden {
                    Some(hidden) => hidden[start + i],
                    None => {
                        let mut p = p.iter().zip(bounds);
                        p.all(|(&v, [lo, hi])| (*lo..=*hi).contains(&usize::from(v)))
                    }
                };
                if skip {
                    continue;
                }
                *kept += 1;
                let color = self.reading.palette.map(|map| &map[usize::from(p[0])][..]);
                for (sum, &v) in sums.iter_mut().zip(color.unwrap_or(p)) {
                    *sum += u64::from(v);
                }
            }
            start = end;
        }
    }
    /// Escribe una fila de salida con lo sumado y deja la banda lista para otra.
    fn close(&self, lane: &mut Lane, dst: &mut [[u8; 4]]) -> centollo_syntax::Result<()> {
        let [w, _, tw, _] = self.reading.size;
        let rows = std::mem::take(&mut lane.rows);
        if self.reading.transparent.is_some() {
            self.close_visible(lane, rows, dst);
        } else {
            for pixel in dst.iter_mut() {
                pixel[3] = 255;
            }
            if rows == 1 && w == tw {
                self.decode(&mut lane.values);
            } else {
                self.gather(lane);
                self.average(rows, &mut lane.totals, &mut lane.values);
            }
        }
        self.paint(lane, dst)
    }
    fn general(&self, channel: usize, mean: f64) -> u8 {
        let [a, b] = self.reading.ranges[channel];
        byte64(a * 255. + (b - a) * mean)
    }
    /// `Decode` sobre muestras sin promediar.
    fn decode(&self, values: &mut [u8]) {
        match self.scale {
            Scale::Same => {}
            Scale::Inverse => values.iter_mut().for_each(|v| *v = 255 - *v),
            Scale::Other => {
                for sample in values.chunks_exact_mut(self.depth) {
                    for (k, v) in sample.iter_mut().enumerate() {
                        *v = self.general(k, f64::from(*v));
                    }
                }
            }
        }
    }
    fn average(&self, rows: usize, totals: &mut [u64], values: &mut Vec<u8>) {
        values.clear();
        // Salvo en los extremos, las celdas tienen uno de dos anchos. El cuarto
        // de unidad evita que el producto por el inverso caiga por debajo de un
        // cociente exacto.
        let least = self.inner[0];
        let shape = |width: usize| {
            let size = (width * rows) as u64;
            let half = match self.scale {
                Scale::Inverse => (size.max(1) - 1) / 2,
                _ => size / 2,
            };
            (size, half, 1. / size.max(1) as f64)
        };
        let usual = [least, least + 1].map(shape);
        let mut start = 0;
        for (sums, &end) in totals.chunks_exact(self.depth).zip(&self.ends) {
            let width = end - start;
            start = end;
            let (size, half, inverse) = match width.wrapping_sub(least) {
                k @ 0..=1 => usual[k],
                _ => shape(width),
            };
            let mean = |&sum: &u64| (((sum + half) as f64 + 0.25) * inverse) as u8;
            match self.scale {
                Scale::Same => values.extend(sums.iter().map(mean)),
                Scale::Inverse => values.extend(sums.iter().map(|sum| 255 - mean(sum))),
                Scale::Other => {
                    let sums = sums.iter().enumerate();
                    values.extend(sums.map(|(c, &sum)| self.general(c, sum as f64 / size as f64)));
                }
            }
        }
        totals.fill(0);
    }
    fn close_visible(&self, lane: &mut Lane, rows: usize, dst: &mut [[u8; 4]]) {
        lane.values.clear();
        let mut start = 0;
        let cells = lane.totals.chunks_exact_mut(self.depth);
        let cells = cells.zip(&mut lane.kept).zip(&self.ends).zip(dst);
        for (((sums, kept), &end), pixel) in cells {
            let all = (rows * (end - start)) as u64;
            start = end;
            let seen = std::mem::take(kept);
            let count = seen.max(1) as f64;
            let means = sums.iter().enumerate();
            let means = means.map(|(k, &sum)| self.general(k, sum as f64 / count));
            lane.values.extend(means);
            pixel[3] = ((255 * seen + all / 2) / all) as u8;
            sums.fill(0);
        }
    }
    fn paint(&self, lane: &mut Lane, dst: &mut [[u8; 4]]) -> centollo_syntax::Result<()> {
        let values = &lane.values[..];
        #[cfg(feature = "icc")]
        if let Some(profile) = &mut lane.profile {
            return profile.convert(values, dst);
        }
        if let Some(tones) = &mut lane.tones {
            for (pixel, sample) in dst.iter_mut().zip(values.chunks_exact(self.depth)) {
                pixel[..3].copy_from_slice(&tones.color(sample)?);
            }
            return Ok(());
        }
        match self.depth {
            1 => {
                for (pixel, &v) in dst.iter_mut().zip(values) {
                    [pixel[0], pixel[1], pixel[2]] = [v; 3];
                }
            }
            3 => {
                for (pixel, color) in dst.iter_mut().zip(values.as_chunks::<3>().0) {
                    [pixel[0], pixel[1], pixel[2]] = *color;
                }
            }
            n => {
                for (pixel, ink) in dst.iter_mut().zip(values.chunks_exact(n)) {
                    for (c, &v) in pixel[..3].iter_mut().zip(ink) {
                        *c = 255 - v.saturating_add(ink[3]);
                    }
                }
            }
        }
        Ok(())
    }
}
impl Lane {
    /// Otra banda igual, sin nada sumado.
    fn fresh(&self) -> Self {
        Self {
            columns: vec![0; self.columns.len()],
            lines: 0,
            totals: vec![0; self.totals.len()],
            kept: vec![0; self.kept.len()],
            rows: 0,
            samples: Vec::new(),
            colors: Vec::new(),
            hidden: Vec::new(),
            values: Vec::new(),
            tones: self.tones.as_ref().map(|t| Tones::new(&t.space)),
            #[cfg(feature = "icc")]
            profile: self.profile.clone(),
        }
    }
}
fn fold<const N: usize, T: Copy + Into<u32>>(source: &[T], ends: &[usize], totals: &mut [u64]) {
    let source = source.as_chunks::<N>().0;
    let mut start = 0;
    for (sums, &end) in totals.as_chunks_mut::<N>().0.iter_mut().zip(ends) {
        // Un tramo así no desborda 32 bits aunque cada columna sume 257 filas.
        for part in source[start..end].chunks(1 << 16) {
            let mut near = [0u32; N];
            for sample in part {
                for k in 0..N {
                    near[k] += sample[k].into();
                }
            }
            for k in 0..N {
                sums[k] += u64::from(near[k]);
            }
        }
        start = end;
    }
}
/// Muestras de una fila en bytes. De las de 16 bits queda el byte alto.
fn expand(row: &[u8], bits: usize, samples: &mut Vec<u8>, count: usize) {
    if bits == 1 {
        // Reutilizar la fila del hilo. Cada consulta escribe ocho muestras,
        // salvo el último byte cuando el ancho no es múltiplo de ocho.
        samples.resize(count, 0);
        let (groups, tail) = samples.as_chunks_mut::<8>();
        for (group, &v) in groups.iter_mut().zip(row) {
            *group = BITS[usize::from(v)];
        }
        if !tail.is_empty() {
            tail.copy_from_slice(&BITS[usize::from(row[groups.len()])][..tail.len()]);
        }
        return;
    }
    samples.clear();
    match bits {
        2 => samples.extend(
            row.iter()
                .flat_map(|&v| [v >> 6, v >> 4 & 3, v >> 2 & 3, v & 3].map(|v| v * 85)),
        ),
        4 => samples.extend(row.iter().flat_map(|&v| [v >> 4, v & 15].map(|v| v * 17))),
        _ => samples.extend(row.as_chunks::<2>().0.iter().map(|v| v[0])),
    }
    samples.truncate(count);
}

#[cfg(test)]
mod tests {
    use super::super::super::Cancel;
    use super::*;
    use std::sync::Arc;

    /// Media de cada celda con las cuentas hechas de una en una.
    fn check(size: [usize; 4], channels: usize, bits: usize, range: [f64; 2], piece: usize) {
        let [w, h, tw, th] = size;
        let stride = (w * channels * bits).div_ceil(8);
        let data: Vec<_> = (0..stride * h).map(|i| (i * 7 + i / 31) as u8).collect();
        let sample = |x: usize, y: usize, k: usize| {
            let i = x * channels + k;
            let row = &data[y * stride..][..stride];
            match bits {
                8 => u64::from(row[i]),
                16 => u64::from(row[2 * i]),
                _ => {
                    let mask = (1u8 << bits) - 1;
                    let v = row[i * bits / 8] >> (8 - bits - i * bits % 8) & mask;
                    u64::from(v * (255 / mask))
                }
            }
        };
        let mut expected = Vec::new();
        for y in 0..th {
            for x in 0..tw {
                let mean = |k: usize| {
                    let (mut sum, mut count) = (0, 0);
                    for j in y * h / th..(y + 1) * h / th {
                        for i in x * w / tw..(x + 1) * w / tw {
                            sum += sample(i, j, k);
                            count += 1;
                        }
                    }
                    let [a, b] = range;
                    byte64(a * 255. + (b - a) * sum as f64 / f64::from(count))
                };
                expected.push(match channels {
                    1 => [mean(0), mean(0), mean(0), 255],
                    3 => [mean(0), mean(1), mean(2), 255],
                    _ => {
                        let key = mean(3);
                        let [r, g, b] = [0, 1, 2].map(|k| 255 - mean(k).saturating_add(key));
                        [r, g, b, 255]
                    }
                });
            }
        }
        let keep: Cancel = Arc::new(|| false);
        for workers in [1, 5] {
            let reading = Reading {
                size,
                channels,
                bits,
                palette: None,
                space: None,
                #[cfg(feature = "icc")]
                profile: None,
                ranges: &[range; INKS],
                transparent: None,
            };
            let mut cells = Cells::new(reading, (workers, 256 << 20), &keep).unwrap();
            for part in data.chunks(piece) {
                cells.push(part).unwrap();
                // Forzar cortes dentro de una celda sin generar bloques de 4 MiB.
                if bits == 1 && channels == 1 {
                    cells.flush().unwrap();
                }
            }
            assert!(cells.finish().unwrap() == expected, "{size:?} {bits}");
        }
    }

    #[test]
    fn means_are_exact_for_every_depth_range_and_piece() {
        for size in [
            [7, 9, 7, 9],
            [10, 4, 5, 4],
            [3, 11, 3, 7],
            [1073, 991, 301, 245],
            [1031, 1589, 1, 1],
            [901, 700, 900, 700],
        ] {
            for bits in [1, 4, 8, 16] {
                check(size, 1, bits, [0., 1.], 1 << 30);
                check(size, 3, bits, [1., 0.], 4099);
            }
            check(size, 1, 2, [1., 0.], 77_777);
            check(size, 4, 8, [0.25, 0.75], 1 << 30);
            check(size, 4, 8, [0., 1.], 1 << 20);
        }
    }

    #[test]
    fn indexed_cells_average_colors_across_partial_rows() {
        let keep: Cancel = Arc::new(|| false);
        let colors: Vec<_> = (0..=255u8)
            .map(|k| [k, k.rotate_left(5), 255 - k])
            .collect();
        let indices: Vec<_> = (0..17 * 13).map(|n| (n * 47) as u8).collect();
        let rgb: Vec<_> = indices
            .iter()
            .flat_map(|&i| colors[usize::from(i)])
            .collect();
        for size in [
            [17, 13, 17, 13],
            [17, 13, 9, 7],
            [17, 13, 12, 8],
            [17, 13, 10, 5],
        ] {
            let reading = Reading {
                size,
                channels: 1,
                bits: 8,
                palette: Some(&colors),
                space: None,
                #[cfg(feature = "icc")]
                profile: None,
                ranges: &[[0., 1.]; INKS],
                transparent: None,
            };
            let mut indexed = Cells::new(reading, (4, 1 << 20), &keep).unwrap();
            for chunk in indices.chunks(45) {
                indexed.push(chunk).unwrap();
                indexed.flush().unwrap();
            }
            let mut reference = Cells::new(
                Reading {
                    channels: 3,
                    palette: None,
                    ..reading
                },
                (1, 1 << 20),
                &keep,
            )
            .unwrap();
            reference.push(&rgb).unwrap();
            assert_eq!(indexed.finish().unwrap(), reference.finish().unwrap());
        }
    }

    #[test]
    fn direct_rows_match_the_means_with_both_decode_directions() {
        for range in [[0., 1.], [1., 0.]] {
            for w in [13, 14, 25, 26] {
                check([w, 17, 13, 12], 3, 8, range, 37);
                check([w, 17, 13, 12], 1, 8, range, 17);
                check([w, 17, 13, 12], 1, 1, range, 17);
                check([w, 17, 13, 12], 1, 1, range, 1024);
            }
        }
    }

    #[test]
    fn monochrome_prefixes_wrap_and_ignore_padding_in_both_polarities() {
        for range in [[0., 1.], [1., 0.]] {
            for size in [
                [2048, 48, 256, 6],
                [2013, 43, 256, 6],
                [1599, 53, 201, 6],
                [257, 9, 31, 3],
            ] {
                for piece in [1537, 1 << 20] {
                    check(size, 1, 1, range, piece);
                }
            }
        }
    }

    #[test]
    fn wrong_lengths_and_cancellation_are_errors() {
        let ranges = [[0., 1.]; INKS];
        let read = |bytes: usize, cancelled: bool| {
            let reading = Reading {
                size: [10, 10, 5, 5],
                channels: 3,
                bits: 8,
                palette: None,
                space: None,
                #[cfg(feature = "icc")]
                profile: None,
                ranges: &ranges,
                transparent: None,
            };
            let stop: Cancel = Arc::new(move || cancelled);
            let mut cells = Cells::new(reading, (4, 1 << 20), &stop)?;
            cells.push(&vec![9; bytes])?;
            cells.finish()
        };
        assert_eq!(read(300, false).unwrap(), [[9, 9, 9, 255]; 25]);
        for bytes in [0, 29, 270, 299, 301, 330] {
            assert!(read(bytes, false).is_err(), "{bytes}");
        }
        assert!(read(300, true).is_err());
    }
}
