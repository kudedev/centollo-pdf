//! Filas de un JPEG sin marcas de reinicio. Un código Huffman leído desde
//! cualquier punto acaba coincidiendo con la lectura correcta, así que cada hilo
//! empieza en un sitio distinto. Después se busca dónde coincide cada tramo con
//! el anterior, que es donde empieza a valer. Con el lugar de cada fila y el
//! nivel de continua que hereda, se escribe el mismo JPEG con una marca por fila.
use super::stripes::Layout;
use std::sync::Mutex;

/// Con menos hilos, leer dos veces los códigos no compensa.
const LANES: usize = 3;
/// Bits que resuelve la primera consulta.
const FAST: u32 = 10;
/// Fin de bloque. Ningún coeficiente avanza tanto.
const END: u16 = 128;

/// Bytes sin los ceros que siguen a cada 0xFF, y ocho más de margen.
struct Bits {
    data: Vec<u8>,
    count: usize,
}
impl Bits {
    /// Nada si los datos no llegan enteros hasta el final de la imagen.
    fn new(mut source: &[u8]) -> Option<Self> {
        let mut data = Vec::with_capacity(source.len() + 8);
        loop {
            // Un bloque sin 0xFF se copia entero.
            while let Some((block, rest)) = source.split_first_chunk::<32>()
                && !block.iter().fold(false, |any, &b| any | (b == 0xff))
            {
                data.extend_from_slice(block);
                source = rest;
            }
            let at = source.iter().position(|&b| b == 0xff)?;
            data.extend_from_slice(&source[..at]);
            match source.get(at + 1)? {
                0 => data.push(0xff),
                0xd9 => break,
                _ => return None,
            }
            source = &source[at + 2..];
        }
        let count = 8 * data.len();
        data.extend([0; 8]);
        (count < u32::MAX as usize).then_some(Self { data, count })
    }
    /// Al menos 57 bits a partir de una posición, en la parte alta.
    #[inline(always)]
    fn peek(&self, at: usize) -> u64 {
        let bytes = self.data.get(at / 8..).and_then(<[u8]>::first_chunk::<8>);
        bytes.map_or(0, |b| u64::from_be_bytes(*b)) << (at % 8)
    }
}

/// Longitud y símbolo de cada código.
struct Table {
    /// Longitud más bits añadidos, y símbolo o avance. Cero si es más largo.
    fast: [u16; 1 << FAST],
    /// Por longitud, primer código que ya no la tiene, en dieciséis bits, y
    /// diferencia entre el código y el lugar de su símbolo.
    limits: [(u32, i32); 17],
    symbols: Vec<u8>,
    ac: bool,
}
impl Table {
    fn new(source: &[u8], ac: bool) -> Option<Self> {
        let (counts, symbols) = source.split_first_chunk::<16>()?;
        let mut table = Self {
            fast: [0; 1 << FAST],
            limits: [(0, 0); 17],
            symbols: symbols.to_vec(),
            ac,
        };
        let (mut code, mut place) = (0u32, 0);
        for (length, &count) in (1u32..).zip(counts) {
            let first = code;
            code += u32::from(count);
            if code > 1 << length {
                return None;
            }
            for value in first..code {
                let entry = table.entry(length, symbols[place]);
                if length <= FAST
                    && let Some(entry) = entry
                {
                    let shift = FAST - length;
                    table.fast[(value << shift) as usize..((value + 1) << shift) as usize]
                        .fill(entry);
                }
                place += 1;
            }
            table.limits[length as usize] = (code << (16 - length), place as i32 - code as i32);
            code <<= 1;
        }
        Some(table)
    }
    /// Bits que ocupa un símbolo con su código y, según la tabla, cuántos
    /// coeficientes avanza o cuántos bits añade.
    fn entry(&self, length: u32, symbol: u8) -> Option<u16> {
        let size = u16::from(symbol & 15);
        let bits = length as u16 + size;
        let value = match (self.ac, symbol) {
            (false, 0..=11) => size,
            (true, 0) => END,
            (true, 0xf0) => 16,
            (true, _) if (1..=10).contains(&size) => u16::from(symbol >> 4) + 1,
            _ => return None,
        };
        Some(bits | value << 8)
    }
    #[inline(always)]
    fn read(&self, bits: u64) -> Option<(u32, u32)> {
        let entry = match self.fast[(bits >> (64 - FAST)) as usize] {
            0 => self.long(bits)?,
            entry => entry,
        };
        Some((u32::from(entry & 255), u32::from(entry >> 8)))
    }
    #[cold]
    fn long(&self, bits: u64) -> Option<u16> {
        let code = (bits >> 48) as u32;
        let length = (FAST as usize + 1..17).find(|&n| code < self.limits[n].0)?;
        let place = (code >> (16 - length)) as i32 + self.limits[length].1;
        let symbol = self.symbols.get(usize::try_from(place).ok()?)?;
        self.entry(length as u32, *symbol)
    }
}

/// Comienzo de una MCU y suma de las diferencias de continua anteriores. Si
/// `Reader::cycle` no es uno, lo es de un bloque.
#[derive(Clone, Copy, Default)]
struct Mark {
    at: u32,
    levels: [i32; 4],
}
struct Reader<'a> {
    bits: &'a Bits,
    /// Componente y tablas de cada bloque de una MCU.
    blocks: Vec<(usize, &'a Table, &'a Table)>,
    /// Con las mismas tablas para todos los componentes no se distingue cuál es
    /// cada bloque. Entonces un tramo anota todos, y sus niveles por turno.
    cycle: usize,
}
/// Valor de los `size` bits siguientes a un código de continua.
#[inline(always)]
fn level(bits: u64, size: u32) -> i32 {
    if size == 0 {
        return 0;
    }
    let value = (bits >> (64 - size)) as i32;
    let low = value < 1 << (size - 1);
    value - if low { (1 << size) - 1 } else { 0 }
}
impl Reader<'_> {
    /// Pasa un bloque. Devuelve su diferencia de continua.
    #[inline(always)]
    fn block(&self, at: &mut usize, (_, dc, ac): (usize, &Table, &Table)) -> Option<i32> {
        let bits = self.bits.peek(*at);
        let (used, size) = dc.read(bits)?;
        let level = level(bits << (used - size), size);
        *at += used as usize;
        let mut k = 1;
        loop {
            let mut bits = self.bits.peek(*at);
            let mut used = 0;
            // Para reconocer un código hacen falta dieciséis bits.
            while used <= 57 - 16 {
                let (count, skip) = ac.read(bits)?;
                bits <<= count;
                used += count;
                k += skip;
                if k >= 64 {
                    *at += used as usize;
                    let whole = k == 64 || k > u32::from(END);
                    return whole.then_some(level);
                }
            }
            *at += used as usize;
        }
    }
    fn next(&self, mark: &mut Mark) -> Option<()> {
        let mut at = mark.at as usize;
        for &block in &self.blocks {
            let level = &mut mark.levels[block.0];
            *level = level.wrapping_add(self.block(&mut at, block)?);
        }
        mark.at = u32::try_from(at).ok().filter(|_| at <= self.bits.count)?;
        Some(())
    }
    fn step(&self, mark: &mut Mark, turn: usize) -> Option<()> {
        let mut at = mark.at as usize;
        let level = &mut mark.levels[turn];
        *level = level.wrapping_add(self.block(&mut at, self.blocks[0])?);
        mark.at = u32::try_from(at).ok().filter(|_| at <= self.bits.count)?;
        Some(())
    }
    /// Lee desde el bit `from` hasta la primera MCU que empieza en `to` o
    /// después. Si lo leído no tiene sentido, vuelve a empezar un poco más allá.
    fn lane(&self, from: usize, to: usize) -> Vec<Mark> {
        let mut marks = Vec::new();
        let mut from = from as u32;
        while (from as usize) < to {
            let mut mark = Mark {
                at: from,
                ..Mark::default()
            };
            marks.push(mark);
            while (mark.at as usize) < to {
                let turn = (marks.len() - 1) % self.cycle;
                let read = match self.cycle {
                    1 => self.next(&mut mark),
                    _ => self.step(&mut mark, turn),
                };
                if read.is_none() {
                    break;
                }
                marks.push(mark);
            }
            if mark.at as usize >= to {
                break;
            }
            from = marks.last().map_or(from, |last| last.at) + 1;
            marks.clear();
        }
        marks
    }
}

/// Reúne los tramos. Devuelve el comienzo de cada fila de `line` MCU y el final.
fn join(reader: &Reader, lanes: &[Vec<Mark>], [line, lines]: [usize; 2]) -> Option<Vec<Mark>> {
    let total = line * lines;
    let mut rows = Vec::with_capacity(lines + 1);
    // Número de la MCU en `now` y las que se pueden leer aquí, sin repartir.
    let mut index = 0;
    let mut spare = total / 8;
    let mut now = Mark::default();
    for lane in lanes {
        let end = lane.last()?.at;
        let place = loop {
            if now.at >= end {
                break None;
            }
            if let Ok(place) = lane.binary_search_by_key(&now.at, |mark| mark.at) {
                break Some(place);
            }
            spare = spare.checked_sub(1)?;
            if index % line == 0 {
                rows.push(now);
            }
            reader.next(&mut now)?;
            index += 1;
        };
        let Some(place) = place else { continue };
        let marks = &lane[place..];
        let cycle = reader.cycle;
        let turn = |k: usize| if cycle == 1 { k } else { (place + k) % cycle };
        let shift: [i32; 4] =
            std::array::from_fn(|k| now.levels[k].wrapping_sub(marks[0].levels[turn(k)]));
        let real = |mark: &Mark| Mark {
            at: mark.at,
            levels: std::array::from_fn(|k| mark.levels[turn(k)].wrapping_add(shift[k])),
        };
        // La última marca es ya del tramo siguiente.
        let count = (marks.len() - 1) / cycle;
        let first = index.next_multiple_of(line) - index;
        let starts = marks[..count * cycle].iter().step_by(cycle);
        rows.extend(starts.skip(first).step_by(line).map(real));
        index += count;
        now = real(&marks[count * cycle]);
        if index > total {
            return None;
        }
    }
    // Solo puede quedar el relleno del último byte.
    let rest = reader.bits.count - now.at as usize;
    rows.push(now);
    (index == total && rest < 8 && rows.len() == lines + 1).then_some(rows)
}

/// Escribe bits y separa cada 0xFF de una posible marca.
#[derive(Default)]
struct Writer {
    out: Vec<u8>,
    held: u64,
    count: u32,
}
impl Writer {
    /// Añade los `count` bits altos de `bits`, 56 como mucho.
    #[inline(always)]
    fn put(&mut self, bits: u64, count: u32) {
        if count == 0 {
            return;
        }
        let bits = bits & !(u64::MAX >> count);
        self.held |= bits >> self.count;
        let free = 64 - self.count;
        if count < free {
            self.count += count;
            return;
        }
        self.flush(self.held, 8);
        self.held = bits << free;
        self.count = count - free;
    }
    #[inline(always)]
    fn flush(&mut self, word: u64, bytes: usize) {
        const ONES: u64 = 0x0101_0101_0101_0101;
        // Algún byte de `word` es 0xFF si alguno de su inverso es cero.
        let other = !word;
        if other.wrapping_sub(ONES) & word & (ONES << 7) == 0 {
            self.out.extend_from_slice(&word.to_be_bytes()[..bytes]);
            return;
        }
        for byte in &word.to_be_bytes()[..bytes] {
            self.out.push(*byte);
            if *byte == 0xff {
                self.out.push(0);
            }
        }
    }
    fn copy(&mut self, bits: &Bits, mut from: usize, to: usize) {
        while from < to {
            let count = (to - from).min(56);
            self.put(bits.peek(from), count as u32);
            from += count;
        }
    }
    /// Completa el último byte con unos.
    fn finish(mut self) -> Vec<u8> {
        self.put(u64::MAX, self.count.wrapping_neg() % 8);
        self.flush(self.held, self.count as usize / 8);
        self.out
    }
}

/// Código de cada tamaño de continua y su longitud.
type Codes = [(u16, u32); 12];
/// Tabla de continua con un código para cada tamaño. Los que faltan se añaden al
/// final con dieciséis bits, y los que había no cambian.
fn complete(table: &[u8]) -> Option<(Vec<u8>, Codes)> {
    let (counts, symbols) = table.split_first_chunk::<16>()?;
    let missing: Vec<u8> = (0..12).filter(|n| !symbols.contains(n)).collect();
    let mut counts = *counts;
    counts[15] = counts[15].checked_add(missing.len() as u8)?;
    let mut out = counts.to_vec();
    out.extend(symbols);
    out.extend(missing);
    let mut codes = [(0, 0); 12];
    let (mut code, mut place) = (0u32, 16);
    for (length, count) in (1u32..).zip(counts) {
        for _ in 0..count {
            // El código de todo unos no se usa.
            if code >= (1 << length) - 1 {
                return None;
            }
            *codes.get_mut(usize::from(out[place]))? = (code as u16, length);
            code += 1;
            place += 1;
        }
        code <<= 1;
    }
    Some((out, codes))
}

/// Cabecera con una marca de reinicio por fila de MCU, y datos de cada fila.
pub(super) fn split(
    source: &[u8],
    layout: &Layout,
    [line, lines]: [usize; 2],
    workers: usize,
) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    let workers = workers.min(lines);
    let components = &layout.components;
    let same = components.windows(2).all(|pair| pair[0].1 == pair[1].1);
    let cycle = if same { components.len() } else { 1 };
    // Con una tabla común, el giro solo se deduce si hay un bloque de cada uno.
    if workers < LANES
        || !(1..=4).contains(&components.len())
        || cycle > 1 && components.iter().any(|c| c.0 != 1)
    {
        return None;
    }
    let interval = u16::try_from(line).ok()?;
    let mut tables: [[Option<Table>; 4]; 2] = Default::default();
    let mut head = source[..layout.scan].to_vec();
    let mut codes = [[(0, 0); 12]; 4];
    for (_, own) in components {
        for (class, &id) in own.iter().enumerate() {
            let known = tables[class].get_mut(id)?;
            if known.is_some() {
                continue;
            }
            let table = layout.tables[class][id]?;
            *known = Some(Table::new(table, class == 1)?);
            if class == 0 {
                let (table, own) = complete(table)?;
                codes[id] = own;
                head.extend([0xff, 0xc4]);
                head.extend((table.len() as u16 + 3).to_be_bytes());
                head.push(id as u8);
                head.extend(table);
            }
        }
    }
    head.extend([0xff, 0xdd, 0, 4]);
    head.extend(interval.to_be_bytes());
    head.extend_from_slice(&source[layout.scan..layout.data]);

    let bits = Bits::new(&source[layout.data..])?;
    let mut blocks = Vec::new();
    for (k, &(count, [dc, ac])) in components.iter().enumerate() {
        let block = (k, tables[0][dc].as_ref()?, tables[1][ac].as_ref()?);
        blocks.extend(std::iter::repeat_n(block, count));
    }
    let reader = Reader {
        bits: &bits,
        blocks,
        cycle,
    };
    let mut lanes = vec![Vec::new(); workers];
    // El relleno del último byte no es otra MCU.
    let last = bits.count.saturating_sub(7);
    let edge = |k: usize| (k * (bits.count / 8) / workers * 8).min(last);
    each(workers, lanes.iter_mut().enumerate(), |(k, lane)| {
        *lane = reader.lane(edge(k), edge(k + 1))
    });
    let rows = join(&reader, &lanes, [line, lines])?;
    drop(lanes);
    let row = |pair: &[Mark]| {
        let mut at = pair[0].at as usize;
        let mut out = Writer::default();
        let mut copied = at;
        let mut last = None;
        // Solo cambia la continua del primer bloque de cada componente, que
        // después de una marca se cuenta desde cero.
        for &block in &reader.blocks {
            let start = at;
            let level = reader.block(&mut at, block)?;
            if last == Some(block.0) {
                continue;
            }
            last = Some(block.0);
            out.copy(&bits, copied, start);
            let level = pair[0].levels[block.0].checked_add(level)?;
            let size = 32 - level.unsigned_abs().leading_zeros();
            let (code, length) = *codes[components[block.0].1[0]].get(size as usize)?;
            out.put(u64::from(code) << (64 - length), length);
            let extra = if level < 0 { level - 1 } else { level } as u64;
            if size > 0 {
                out.put(extra << (64 - size), size);
            }
            copied = start + block.1.read(bits.peek(start))?.0 as usize;
        }
        out.copy(&bits, copied, pair[1].at as usize);
        Some(out.finish())
    };
    let mut parts = vec![None; lines];
    let grain = lines.div_ceil(4 * workers);
    each(
        workers,
        parts.chunks_mut(grain).enumerate(),
        |(n, parts)| {
            for (part, pair) in parts.iter_mut().zip(rows[n * grain..].windows(2)) {
                *part = row(pair);
            }
        },
    );
    Some((head, parts.into_iter().collect::<Option<_>>()?))
}
/// Reparte `items` entre hilos, incluido el actual.
fn each<T>(workers: usize, items: impl Iterator<Item = T> + Send, run: impl Fn(T) + Sync) {
    let items = Mutex::new(items);
    let work = || {
        loop {
            let next = items.lock().ok().and_then(|mut items| items.next());
            let Some(item) = next else { break };
            run(item);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..workers {
            let _ = std::thread::Builder::new().spawn_scoped(scope, work);
        }
        work();
    });
}
