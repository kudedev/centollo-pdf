//! Flujos de objetos para la reescritura completa. Los objetos con generación
//! distinta de cero y las longitudes indirectas permanecen fuera de los grupos.
use super::super::optimize::deflate;
use super::*;

type Offsets = BTreeMap<u32, (usize, u16)>;
pub(super) struct Pack {
    next: u32,
    limit: u32,
    root: Id,
    index: BTreeMap<u32, (u32, u16)>,
    header: Vec<u8>,
    body: Vec<u8>,
    count: u16,
}

impl Pack {
    pub fn new(rev: &Revision) -> Option<Self> {
        let limit = rev.document.options().objects.min(8_000_000) as u32;
        // La última referencia es siempre la del propio flujo XRef.
        if !rev.optimized
            || rev.next < 8
            || rev.next >= limit
            || (rev.next as usize + 1) * 7 > rev.document.options().surface_bytes / 2
        {
            return None;
        }
        Some(Self {
            next: rev.next,
            limit,
            root: rev.document.index().root,
            index: BTreeMap::new(),
            header: vec![],
            body: vec![],
            count: 0,
        })
    }

    fn flush(&mut self, out: &mut Output<impl Write>, offsets: &mut Offsets) -> Result<()> {
        if self.count == 0 {
            return Ok(());
        }
        let mut d = dict([
            ("Type", name("ObjStm")),
            ("N", number(self.count as usize)),
            ("First", number(self.header.len())),
        ]);
        self.header.append(&mut self.body);
        let packed = deflate(&self.header, self.header.len(), out.cancel)?;
        if packed.is_some() {
            put(&mut d, "Filter", name("FlateDecode"));
        }
        let data = packed.as_deref().unwrap_or(&self.header);
        put(&mut d, "Length", number(data.len()));
        out.object(offsets, Id(self.next, 0), &Value::Dict(d), Some(data))?;
        self.next += 1;
        self.header.clear();
        self.count = 0;
        Ok(())
    }

    pub fn object(
        &mut self,
        out: &mut Output<impl Write>,
        offsets: &mut Offsets,
        id: Id,
        v: &Value,
        data: Option<&[u8]>,
    ) -> Result<()> {
        if data.is_some()
            || id.1 != 0
            || id == self.root
            || !matches!(v, Value::Array(_) | Value::Dict(_))
        {
            return out.object(offsets, id, v, data);
        }
        if self.count == 128 || self.body.len() >= limits::PACKED {
            self.flush(out, offsets)?;
        }
        if self.next + 1 >= self.limit {
            return out.object(offsets, id, v, None);
        }
        let offset = self.body.len();
        value(&mut self.body, v)?;
        if self.body.len() - offset > limits::PACKED {
            self.body.truncate(offset);
            return out.object(offsets, id, v, None);
        }
        if offsets.insert(id.0, (0, 0)).is_some() {
            return Err(Error::Pdf("objeto repetido"));
        }
        self.index.insert(id.0, (self.next, self.count));
        write!(self.header, "{} {offset} ", id.0)?;
        self.body.push(b'\n');
        self.count += 1;
        Ok(())
    }

    pub fn finish(
        mut self,
        out: &mut Output<impl Write>,
        mut offsets: Offsets,
        mut trailer: Dict,
    ) -> Result<()> {
        self.flush(out, &mut offsets)?;
        let start = out.offset;
        offsets.insert(self.next, (start, 0));
        let size = self.next as usize + 1;
        let mut rows = Vec::with_capacity(size * 7);
        for n in 0..=self.next {
            if n % 4096 == 0 {
                out.check()?;
            }
            let (kind, position, slot) = if let Some(&(stream, i)) = self.index.get(&n) {
                (2, stream, i)
            } else if let Some(&(offset, generation)) = offsets.get(&n) {
                (
                    1,
                    u32::try_from(offset).map_err(|_| Error::Limit("desplazamiento de objeto"))?,
                    generation,
                )
            } else {
                (0, 0, u16::MAX)
            };
            rows.push(kind);
            rows.extend_from_slice(&position.to_be_bytes());
            rows.extend_from_slice(&slot.to_be_bytes());
        }
        let packed = deflate(&rows, rows.len().saturating_sub(24), out.cancel)?;
        if packed.is_some() {
            put(&mut trailer, "Filter", name("FlateDecode"));
        }
        let data = packed.as_deref().unwrap_or(&rows);
        put(&mut trailer, "Type", name("XRef"));
        put(&mut trailer, "Size", number(size));
        put(&mut trailer, "W", numbers([1., 4., 2.]));
        put(&mut trailer, "Length", number(data.len()));
        out.object(
            &mut Offsets::new(),
            Id(self.next, 0),
            &Value::Dict(trailer),
            Some(data),
        )?;
        write!(out, "startxref\n{start}\n%%EOF\n")?;
        out.flush()?;
        out.check()
    }
}
