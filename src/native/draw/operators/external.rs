//! Objetos externos: imágenes y formularios de los recursos.
use super::*;

impl Draw<'_> {
    /// `Do`. Un objeto oculto por una marca no llega aquí: `operator` lo
    /// descarta antes.
    pub(super) fn external_object(&mut self, a: &[Value], res: &Dict) -> Result<()> {
        // En algunas celdas y formularios el productor dejó la
        // categoría XObject solo en los recursos de la página.
        let table = res
            .opt("XObject")
            .or(self.page_objects)
            .ok_or(Error::Pdf("XObject"))?;
        let objects = self.memory.resolve(self.doc, table)?;
        let id = objects
            .dict()?
            .get(only(a)?.name()?)
            .ok_or(Error::Pdf("XObject"))?
            .id()?;
        let object = self.memory.object(self.doc, id)?;
        let d = object.value.dict()?;
        if !self.doc.object_visible(d)? {
            return Ok(());
        }
        match d.req("Subtype")?.name()? {
            #[cfg(feature = "fonts")]
            b"Image" if self.fonts.extracted.is_some() => {
                let long = ["Width", "Height"]
                    .into_iter()
                    .filter_map(|k| d.opt(k)?.uint().ok())
                    .max()
                    .unwrap_or(0);
                if self.visible() && long >= 128 {
                    let [a, b, c, d, _, _] = self.state.matrix.0;
                    self.fonts.image_area += (a * d - b * c).abs();
                }
            }
            b"Image" => {
                // Sin dimensiones no hay una cuadrícula que decodificar.
                // Una referencia indirecta sí puede ser una dimensión.
                if self.doc.preview()
                    && ["Width", "Height"]
                        .iter()
                        .all(|k| !matches!(d.opt(k), Some(Value::Num(_) | Value::Ref(_))))
                {
                    return Ok(());
                }
                self.once(Some(id), |draw| {
                    let stream = object.stream.clone().ok_or(Error::Pdf("imagen"))?;
                    draw.image(d, images::Input::Object(id, stream), res)
                })?
            }
            b"Form"
                if self.doc.preview() && object.stream.is_none() && d.opt("Length").is_none() =>
            {
                return Ok(());
            }
            b"Form" => {
                if self.doc.preview() && !self.extracting() {
                    // Un formulario que vuelve a llamar a un antecesor
                    // conserva lo demás que dibuja.
                    if self.active.contains(&id) && self.tolerant() {
                        self.stats.recovered += 1;
                        return Ok(());
                    }
                    if let Some(bounds) = d.opt("BBox") {
                        let mut empty = false;
                        self.once(Some(id), |_| {
                            let [x, y, a, b] = bounds.rectangle()?;
                            empty = x == a || y == b;
                            Ok(())
                        })?;
                        if empty {
                            return Ok(());
                        }
                    }
                }
                if self.memory.is_broken(id) && self.tolerant() {
                    self.stats.recovered += 1;
                    return Ok(());
                }
                if d.opt("Group").is_some() && !self.extracting() {
                    let mut done = false;
                    self.once(Some(id), |draw| {
                        done = draw.draw_group(id, d, res)?;
                        Ok(())
                    })?;
                    if done {
                        return Ok(());
                    }
                }
                if self.active.len() >= 32 || !self.active.insert(id) {
                    return Err(Error::Limit("formularios"));
                }
                let nested = if let Some(v) = d.opt("Resources") {
                    Some(self.memory.resolve(self.doc, v)?)
                } else {
                    None
                };
                let res = if let Some(v) = &nested {
                    v.dict()?
                } else {
                    res
                };
                let saved = self.state.clone();
                let stack = std::mem::take(&mut self.stack);
                let path = std::mem::take(&mut self.path);
                let clip = self.clip.take();
                let prev = self.canvas.save_clip();
                let parent = self.base;
                // El formulario no puede dejar trabajo pendiente en el flujo
                // padre, ni tomar prestadas sus marcas o su recorte. Conservar
                // la pila de objetos activos para detectar llamadas cíclicas.
                let separate = self.active.len() == 1
                    && self.charproc.is_none()
                    && self.pattern_depth == 0
                    && self.plate.is_none()
                    && self.recorded.is_none()
                    && !self.extracting()
                    && object
                        .stream
                        .as_ref()
                        .is_some_and(|s| s.len() > limits::LIST);
                let outer =
                    separate.then(|| std::mem::replace(&mut self.handoff, Handoff::new(true)));
                let drawn = self.form_content(id, d, res);
                if let Some(parent) = outer {
                    self.handoff = parent;
                }
                self.base = parent;
                self.canvas.restore_clip(prev)?;
                self.path = path;
                self.clip = clip;
                self.stack = stack;
                self.state = saved;
                self.active.remove(&id);
                drawn?
            }
            _ => return Err(Error::Unsupported("XObject")),
        }
        Ok(())
    }
}
