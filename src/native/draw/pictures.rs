//! Fotografías independientes dentro de la misma página. Solo se adelanta
//! la lectura de imágenes ya solicitadas. El recorte y el orden de pintura
//! se conservan incluso si los hilos terminan en otro orden.
use super::*;
use centollo_syntax::Object;
use std::sync::Arc;

pub(super) struct Picture {
    id: Id,
    object: Arc<Object>,
    matrix: Matrix,
    clip: Clip,
    intent: colors::Intent,
    bytes: usize,
    cost: usize,
    ready: Option<images::Prepared>,
}

impl Draw<'_> {
    /// Solo colores de dispositivo sin máscaras ni recursos indirectos.
    /// El resto se lee en el acto, con todos los puestos de la superficie.
    pub(super) fn queue_picture(&mut self, args: &[Value], res: &Dict) -> Option<()> {
        if self.canvas.workers() < 2
            || !self.active.is_empty()
            || self.pattern_depth != 0
            || self.plate.is_some()
            || self.recorded.is_some()
            || self.extracting()
            || self.state.colorless
            || !self.visible()
            || self.doc.access().is_some()
            || self.state.composite != Default::default()
            || self.pictures.len() >= 16
        {
            return None;
        }
        #[cfg(feature = "fonts")]
        if self.charproc.is_some() {
            return None;
        }
        let clip = self.canvas.snapshot_clip();
        if !clip.compact() {
            return None;
        }
        let matrix = self.state.matrix;
        matrix.inverse()?;
        if self.canvas.outside(matrix, [0., 0., 1., 1.]) {
            return None;
        }
        let table = self.memory.resolve(self.doc, res.opt("XObject")?).ok()?;
        let name = only(args).ok()?.name().ok()?;
        let id = table.dict().ok()?.get(name)?.id().ok()?;
        if (self.doc.0.preview && self.memory.is_broken(id))
            || self.pictures.iter().any(|p| p.id == id)
        {
            return None;
        }
        let object = self.memory.object(self.doc, id).ok()?;
        let d = object.value.dict().ok()?;
        let raw = object.stream.as_ref()?;
        if d.opt("Subtype")?.name().ok()? != b"Image"
            || !matches!(d.opt("Filter")?.name().ok()?, b"DCTDecode" | b"DCT")
            || d.opt("BitsPerComponent")?.uint().ok()? != 8
            || [
                "OC",
                "F",
                "ImageMask",
                "Mask",
                "SMask",
                "Intent",
                "DecodeParms",
                "DP",
            ]
            .iter()
            .any(|k| d.opt(k).is_some())
            || self.images.contains_offset(raw.start)
        {
            return None;
        }
        let channels = match d.opt("ColorSpace")?.name().ok()? {
            b"DeviceGray" => 1,
            b"DeviceRGB" => 3,
            b"DeviceCMYK" => 4,
            _ => return None,
        };
        let w = d.opt("Width")?.uint().ok()?;
        let h = d.opt("Height")?.uint().ok()?;
        if w.max(h) > 16384 {
            return None;
        }
        let pixels = w.checked_mul(h)?;
        if !(32768..=2 << 20).contains(&pixels) {
            return None;
        }
        let bytes = pixels * channels;
        let cost = pixels * 20 + (w + h) * 64;
        let options = &self.doc.0.options;
        if cost + self.pictures.iter().map(|p| p.cost).sum::<usize>()
            > options.surface_bytes.min(192 << 20)
            || (bytes + self.pictures.iter().map(|p| p.bytes).sum::<usize>()) as u64
                > options
                    .decoded_bytes
                    .saturating_sub(self.stats.bytes_decoded)
        {
            return None;
        }
        self.pictures.push(Picture {
            id,
            object,
            matrix,
            clip,
            intent: self.state.intent,
            bytes,
            cost,
            ready: None,
        });
        Some(())
    }

    pub(super) fn paint_pictures(&mut self) -> Result<()> {
        if self.pictures.is_empty() {
            return Ok(());
        }
        let mut batch = std::mem::take(&mut self.pictures);
        let workers = self.canvas.workers().min(batch.len());
        let doc = self.doc;
        let stop = self.cancelled;
        let cost = batch.iter().map(|p| p.cost).sum::<usize>();
        let _stage = stage(Stage::Image);
        let funds = (workers > 1).then(|| doc.reserve(cost).ok()).flatten();
        if funds.is_some() {
            let mut work: Vec<_> = batch.iter_mut().collect();
            work.sort_unstable_by_key(|p| std::cmp::Reverse(p.cost));
            let work = std::sync::Mutex::new(work.into_iter());
            let read = || loop {
                let Some(p) = work.lock().unwrap().next() else {
                    break;
                };
                if stop() {
                    break;
                }
                p.ready = images::prepare(doc, p.id, &p.object, p.matrix, p.intent, stop);
            };
            std::thread::scope(|scope| {
                for _ in 1..workers {
                    let _ = std::thread::Builder::new().spawn_scoped(scope, read);
                }
                read();
            });
        }
        let clip = self.canvas.save_clip();
        self.canvas.set_composite(Default::default())?;
        for p in batch {
            if stop() {
                return Err(Error::Cancelled);
            }
            self.canvas.restore_clip(p.clip)?;
            let d = p.object.value.dict()?;
            let result = self.once(Some(p.id), |draw| {
                if let Some(ready) = p.ready {
                    ready.paint(doc, draw.canvas, d, draw.stats, &mut draw.images)
                } else {
                    let range = p.object.stream.clone().ok_or(Error::Pdf("imagen"))?;
                    images::draw(
                        doc,
                        draw.canvas,
                        d,
                        images::Input::Object(p.id, range),
                        (p.matrix, [0.; 3], p.intent),
                        stop,
                        (draw.stats, &mut draw.images, &mut draw.last_profile),
                    )
                }
            });
            self.forgive(result)?;
        }
        self.canvas.restore_clip(clip)?;
        Ok(())
    }
}
