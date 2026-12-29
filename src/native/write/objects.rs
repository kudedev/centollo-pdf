//! Una selección pertenece a una aparición en el contenido de una página.
//! Su recurso puede aparecer muchas veces, incluso en la misma instrucción
//! de un flujo compartido por varias páginas.
#[cfg(all(feature = "arabic", feature = "cjk"))]
mod reflow;
mod scan;
#[cfg(feature = "fonts")]
mod text;
use super::super::{Inner, filters, pages::Page};
use super::marks::Pictures;
use super::*;
use std::{io::Write, ops::Range, sync::Weak};

#[derive(Clone, Debug, PartialEq)]
pub enum ObjectKind {
    Image {
        width: usize,
        height: usize,
    },
    #[cfg(feature = "fonts")]
    Text {
        value: String,
        font: String,
        size: f64,
    },
}

/// Selección estable sobre el documento original, válida entre deshacer y rehacer.
#[derive(Clone, Debug)]
pub struct PageObject<K = ObjectKind>(Arc<Site>, K);

/// Gráficos editables sin modificar los recursos que comparten.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GraphicKind {
    /// Trazado continuo delimitado por sus vértices y puntos de control.
    Path,
    /// Una invocación Do de un XObject Form, con su matriz y su BBox.
    Form,
}

pub type GraphicObject = PageObject<GraphicKind>;

#[derive(Debug)]
pub(in crate::native::write) struct Site {
    source: Weak<Inner>,
    page: usize,
    // map transforma la caja unidad en el cuadrilátero visible.
    map: Matrix,
    range: Range<usize>,
    target: Target,
}
#[derive(Debug)]
enum Target {
    Paint {
        resource: Option<Id>,
        // Incluye el recorte si pertenece exclusivamente a la imagen.
        basis: Matrix,
        paint: Range<usize>,
    },
    #[cfg(feature = "fonts")]
    Text {
        encoding: text::Encoding,
        key: Vec<u8>,
        can_wrap: bool,
        #[cfg(all(feature = "arabic", feature = "cjk"))]
        size: f64,
        #[cfg(all(feature = "arabic", feature = "cjk"))]
        line: Matrix,
        #[cfg(all(feature = "arabic", feature = "cjk"))]
        horizontal: f64,
        #[cfg(all(feature = "arabic", feature = "cjk"))]
        spacing: f64,
    },
}

impl PageObject {
    /// Indica si el objeto de origen utiliza escritura vertical Identity-V o un CMap CJK compatible.
    #[cfg(feature = "fonts")]
    pub fn vertical_text(&self) -> bool {
        matches!(
            &self.0.target,
            Target::Text {
                encoding: text::Encoding::Subset { vertical: true, .. },
                ..
            }
        )
    }
}
impl<K> PageObject<K> {
    pub fn page(&self) -> usize {
        self.0.page
    }
    pub fn kind(&self) -> &K {
        &self.1
    }
    /// Esquinas de la caja en puntos de la página visible.
    pub fn corners(&self) -> [[f64; 2]; 4] {
        [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|p| self.0.map.map(p))
    }
    /// [izquierda, arriba, derecha, abajo] en puntos.
    pub fn bounds(&self) -> [f64; 4] {
        super::super::interactive::bounds(self.0.map, [0., 0., 1., 1.])
    }
    /// Prueba geométrica de la caja orientada. Incluye los píxeles transparentes.
    pub fn contains(&self, point: [f64; 2]) -> bool {
        self.0
            .map
            .inverse()
            .is_some_and(|m| m.map(point).into_iter().all(|v| (0.0..=1.0).contains(&v)))
    }
}
impl PageObject {
    fn image(&self) -> Result<Option<Id>> {
        match self.0.target {
            Target::Paint { resource, .. } => Ok(resource),
            #[cfg(feature = "fonts")]
            _ => Err(Error::Unsupported("se requiere una imagen")),
        }
    }
    pub fn shares_image_with(&self, other: &Self) -> bool {
        self.0.source.ptr_eq(&other.0.source)
            && self
                .image()
                .ok()
                .flatten()
                .is_some_and(|id| other.image().ok().flatten() == Some(id))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Content,
    Graphics,
    All,
}

impl Document {
    /// Apariciones editables en orden de pintura. Las anotaciones se consultan aparte.
    /// No se descodifican los píxeles de las imágenes.
    pub fn page_objects(&self, n: usize) -> Result<Vec<PageObject>> {
        self.page_objects_with_cancel(n, || false)
    }
    /// Consulta la cancelación al descomprimir y al recorrer las instrucciones.
    pub fn page_objects_with_cancel(
        &self,
        n: usize,
        cancel: impl Fn() -> bool,
    ) -> Result<Vec<PageObject>> {
        Ok(self.selections(n, &cancel, Selection::Content)?.0)
    }
    /// Trazados y formularios independientes en orden de pintura. Se excluyen
    /// recortes, secuencias marcadas y trazados con cambios de estado internos.
    pub fn page_graphics(&self, n: usize) -> Result<Vec<GraphicObject>> {
        self.page_graphics_with_cancel(n, || false)
    }
    pub fn page_graphics_with_cancel(
        &self,
        n: usize,
        cancel: impl Fn() -> bool,
    ) -> Result<Vec<GraphicObject>> {
        Ok(self.selections(n, &cancel, Selection::Graphics)?.1)
    }
    /// Obtiene texto e imágenes en el primer vector y trazados y formularios
    /// en el segundo. Lee y descomprime el contenido de la página una sola vez.
    pub fn page_selections(&self, n: usize) -> Result<(Vec<PageObject>, Vec<GraphicObject>)> {
        self.page_selections_with_cancel(n, || false)
    }
    pub fn page_selections_with_cancel(
        &self,
        n: usize,
        cancel: impl Fn() -> bool,
    ) -> Result<(Vec<PageObject>, Vec<GraphicObject>)> {
        self.selections(n, &cancel, Selection::All)
    }
    fn selections(
        &self,
        n: usize,
        cancel: &dyn Fn() -> bool,
        mode: Selection,
    ) -> Result<(Vec<PageObject>, Vec<GraphicObject>)> {
        if cancel() {
            return Err(Error::Cancelled);
        }
        // Las selecciones pueden exponer texto y tienen como finalidad la edición.
        if self
            .access()
            .is_some_and(|access| !access.copy || !access.modify)
        {
            return Err(Error::CopyRestricted);
        }
        let page = self.page(n)?;
        let bytes = decoded(self, &page, cancel)?;
        let mut graphics = Vec::new();
        let objects = scan::objects(
            self,
            n,
            &page,
            &bytes,
            cancel,
            mode != Selection::Graphics,
            (mode != Selection::Content).then_some(&mut graphics),
        )?;
        Ok((objects, graphics))
    }
}

/// Los operandos pueden estar repartidos entre varios flujos de Contents.
pub(in crate::native) fn decoded(
    doc: &Document,
    page: &Page,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    let opts = doc.options();
    let limit = opts
        .surface_bytes
        .min(usize::try_from(opts.decoded_bytes).unwrap_or(usize::MAX));
    let mut bytes = Vec::new();
    for &id in &page.contents {
        if cancel() {
            return Err(Error::Cancelled);
        }
        // La unión de dos flujos equivale a un blanco, igual que al dibujar.
        if !bytes.is_empty() {
            bytes.push(b'\n');
        }
        let obj = doc.object(id)?;
        let dict = obj.value.dict()?;
        if dict.opt("F").is_some() || dict.opt("UseCMap").is_some() {
            return Err(Error::Unsupported("flujo de página externo"));
        }
        let raw = doc.stream(id, &obj, "contenido")?;
        let mut stopped = false;
        let result = filters::visit(dict, &raw, limit.saturating_sub(bytes.len()), |part| {
            stopped = cancel();
            if stopped {
                return Err(centollo_syntax::Error::Incomplete);
            }
            if part.len() > limit.saturating_sub(bytes.len()) {
                return Err(centollo_syntax::Error::Limit("contenido editable"));
            }
            bytes
                .try_reserve(part.len())
                .map_err(|_| centollo_syntax::Error::Limit("contenido editable"))?;
            bytes.extend_from_slice(part);
            Ok(())
        });
        if stopped {
            return Err(Error::Cancelled);
        }
        result?;
    }
    Ok(bytes)
}

pub(super) enum Action {
    Transform {
        offset: [f64; 2],
        scale: [f64; 2],
        angle: f64,
    },
    Replace(Image),
    #[cfg(feature = "fonts")]
    Text(Vec<u8>),
    #[cfg(all(feature = "arabic", feature = "cjk"))]
    Reflow(reflow::Block),
    Remove,
}

impl Editor {
    fn check_target<K>(&self, obj: &PageObject<K>) -> Result<()> {
        if !obj.0.source.ptr_eq(&Arc::downgrade(&self.view.inner)) {
            return Err(Error::Pdf("selección de otra revisión"));
        }
        if self.history[..self.cursor].iter().any(|change| {
            matches!(change, Change::Page(n, Mark::Object(other, Action::Remove))
                if *n == obj.page() && other.range == obj.0.range)
        }) {
            return Err(Error::Pdf("objeto ya eliminado"));
        }
        self.room()
    }
    fn modify<K>(&mut self, obj: &PageObject<K>, action: Action) -> Result<()> {
        self.check_target(obj)?;
        self.push(Change::Page(
            obj.page(),
            Mark::Object(obj.0.clone(), action),
        ));
        Ok(())
    }
    /// Mueve en puntos, escala por los ejes visibles y gira en sentido horario
    /// alrededor del centro. Los cambios se acumulan en orden de edición.
    pub fn transform_image(
        &mut self,
        obj: &PageObject,
        offset: [f64; 2],
        scale: [f64; 2],
        degrees: f64,
    ) -> Result<()> {
        obj.image()?;
        self.transform_paint(obj, offset, scale, degrees)
    }
    /// Aplica una transformación local solo a la aparición seleccionada.
    pub fn transform_graphic(
        &mut self,
        obj: &GraphicObject,
        offset: [f64; 2],
        scale: [f64; 2],
        degrees: f64,
    ) -> Result<()> {
        self.transform_paint(obj, offset, scale, degrees)
    }
    fn transform_paint<K>(
        &mut self,
        obj: &PageObject<K>,
        offset: [f64; 2],
        scale: [f64; 2],
        degrees: f64,
    ) -> Result<()> {
        if !offset.iter().all(|v| v.is_finite() && v.abs() <= 1.1e9)
            || !scale.iter().all(|v| (0.0001..=10000.).contains(v))
            || !degrees.is_finite()
        {
            return Err(Error::Size);
        }
        self.modify(
            obj,
            Action::Transform {
                offset,
                scale,
                angle: degrees.rem_euclid(360.),
            },
        )
    }
    /// Conserva la posición y cambia solo la aparición seleccionada.
    pub fn replace_image(&mut self, obj: &PageObject, image: Image) -> Result<()> {
        obj.image()?;
        image.check_replacement(&self.view)?;
        self.modify(obj, Action::Replace(image))
    }
    /// Sustituye el XObject compartido en todo el documento, incluidos formularios.
    pub fn replace_image_everywhere(&mut self, obj: &PageObject, image: Image) -> Result<()> {
        self.check_target(obj)?;
        let id = obj
            .image()?
            .ok_or(Error::Unsupported("imagen en línea sin recurso compartido"))?;
        image.check_replacement(&self.view)?;
        let source = self.view.object(id)?;
        let d = source.value.dict()?;
        // La sustitución global solo admite imágenes autónomas. No perder
        // metadatos ni cambiar el significado de máscaras o tintas especiales.
        if d.keys().any(|k| {
            !matches!(
                k.as_slice(),
                b"Type"
                    | b"Subtype"
                    | b"Width"
                    | b"Height"
                    | b"Length"
                    | b"Filter"
                    | b"DecodeParms"
                    | b"ColorSpace"
                    | b"BitsPerComponent"
                    | b"SMask"
                    | b"Decode"
                    | b"Interpolate"
                    | b"Intent"
                    | b"ImageMask"
            )
        }) || !matches!(d.opt("ColorSpace"),Some(Value::Name(key)) if matches!(key.as_slice(),b"DeviceRGB"|b"DeviceCMYK"))
        {
            return Err(Error::Unsupported(
                "imagen compartida con atributos especiales",
            ));
        }
        self.push(Change::SharedImage(id, image));
        Ok(())
    }
    /// Sustituye una línea sencilla usando la misma fuente, tamaño, matriz y pintura.
    #[cfg(feature = "fonts")]
    pub fn replace_text(&mut self, obj: &PageObject, value: &str) -> Result<()> {
        let Target::Text { encoding, .. } = &obj.0.target else {
            return Err(Error::Unsupported("se requiere texto"));
        };
        let mut out = Vec::new();
        encode::value(&mut out, &Value::Bytes(encoding.encode(value)?))?;
        out.extend_from_slice(b" Tj ");
        self.modify(obj, Action::Text(out))
    }

    /// Recompone una selección con una fuente simple ya declarada en la página.
    /// Las líneas se separan con LF y el interlineado se expresa en unidades
    /// de texto. Solo se desplaza la línea cuando después se restablece la matriz.
    #[cfg(feature = "fonts")]
    pub fn replace_text_block(
        &mut self,
        obj: &PageObject,
        value: &str,
        resource: &[u8],
        size: f64,
        leading: f64,
    ) -> Result<()> {
        self.check_target(obj)?;
        let (Target::Text { key, can_wrap, .. }, ObjectKind::Text { size: original, .. }) =
            (&obj.0.target, obj.kind())
        else {
            return Err(Error::Unsupported("se requiere texto"));
        };
        if !(0.01..=4096.).contains(&size)
            || !(0.01..=16384.).contains(&leading)
            || value.is_empty()
            || value.len() > 4096
            || resource.len() > 512
        {
            return Err(Error::Limit("bloque de texto"));
        }
        if !can_wrap && value.contains('\n') {
            return Err(Error::Unsupported(
                "la siguiente línea depende de la posición actual",
            ));
        }
        let page = self.view.page(obj.page())?;
        let fonts = self.view.resolve(page.resources.req("Font")?)?;
        let font = self.view.resolve(
            fonts
                .dict()?
                .get(resource)
                .ok_or(Error::Pdf("recurso de fuente"))?,
        )?;
        let Some((_, encoding @ text::Encoding::Simple(_))) = text::base_font(font.dict()?) else {
            return Err(Error::Unsupported("codificación de la fuente de destino"));
        };
        let set_font = |out: &mut Vec<u8>, name: &[u8], points: f64| -> Result<()> {
            encode::value(out, &Value::Name(name.to_vec()))?;
            out.push(b' ');
            encode::value(out, &Value::Num(points))?;
            out.extend_from_slice(b" Tf ");
            Ok(())
        };
        let mut out = Vec::new();
        set_font(&mut out, resource, size)?;
        for (i, line) in value.split('\n').enumerate() {
            if i >= 256 {
                return Err(Error::Limit("líneas del bloque"));
            }
            if i > 0 {
                out.extend_from_slice(b"0 ");
                encode::value(&mut out, &Value::Num(-leading))?;
                out.extend_from_slice(b" Td ");
            }
            if !line.is_empty() {
                encode::value(&mut out, &Value::Bytes(encoding.encode(line)?))?;
                out.extend_from_slice(b" Tj ");
            }
        }
        set_font(&mut out, key, *original)?;
        self.modify(obj, Action::Text(out))
    }
    /// Retira la aparición del dibujo. El historial y los recursos pueden conservarla.
    pub fn remove_object<K>(&mut self, obj: &PageObject<K>) -> Result<()> {
        self.modify(obj, Action::Remove)
    }
}

#[derive(Default)]
struct Changes<'a> {
    transform: Matrix,
    image: Option<&'a Image>,
    #[cfg(feature = "fonts")]
    text: Option<&'a Action>,
    remove: bool,
}
impl<'a> Changes<'a> {
    fn apply(&mut self, site: &Site, action: &'a Action) -> Result<()> {
        match action {
            Action::Transform {
                offset: [dx, dy],
                scale: [sx, sy],
                angle,
            } => {
                let [x, y] = self.transform.map(site.map.map([0.5, 0.5]));
                let (s, c) = angle.to_radians().sin_cos();
                let delta = Matrix([sx * c, sx * s, -sy * s, sy * c, x + dx, y + dy])
                    .concat(Matrix([1., 0., 0., 1., -x, -y]));
                self.transform = delta.concat(self.transform);
                if self.transform.inverse().is_none()
                    || self.transform.0.iter().any(|v| v.abs() > 1.1e9)
                {
                    return Err(Error::Size);
                }
            }
            Action::Replace(img) => self.image = Some(img),
            #[cfg(feature = "fonts")]
            Action::Text(_) => self.text = Some(action),
            #[cfg(all(feature = "arabic", feature = "cjk"))]
            Action::Reflow(_) => self.text = Some(action),
            Action::Remove => self.remove = true,
        }
        Ok(())
    }
}

impl Revision<'_> {
    pub(super) fn edit_content(
        &mut self,
        page: &mut Page,
        marks: &[&Mark],
        pictures: &mut Pictures,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<Id>> {
        let mut edits = BTreeMap::new();
        for mark in marks {
            if let Mark::Object(obj, action) = mark {
                let site = obj.as_ref();
                let (_, changes) = edits
                    .entry(site.range.start)
                    .or_insert((site, Changes::default()));
                changes.apply(site, action)?;
            }
        }
        if edits.is_empty() {
            return Ok(None);
        }
        let src = decoded(self.document, page, cancel)?;
        let mut out = Vec::new();
        let mut cursor = 0;
        for (_, (site, changes)) in edits {
            if cancel() {
                return Err(Error::Cancelled);
            }
            let r = site.range.clone();
            out.extend_from_slice(
                src.get(cursor..r.start)
                    .ok_or(Error::Pdf("ediciones solapadas"))?,
            );
            cursor = r.end;
            out.push(b' ');
            if changes.remove {
                continue;
            }
            match &site.target {
                Target::Paint { basis, paint, .. } => {
                    let transform = changes.transform != Matrix::default();
                    if transform {
                        let local = basis
                            .inverse()
                            .ok_or(Error::Size)?
                            .concat(changes.transform)
                            .concat(*basis);
                        if local.inverse().is_none() {
                            return Err(Error::Size);
                        }
                        let [a, b, c, d, e, f] = local.0;
                        writeln!(out, "q {a} {b} {c} {d} {e} {f} cm")?;
                    }
                    out.extend_from_slice(&src[r.start..paint.start]);
                    if let Some(img) = changes.image {
                        let id = self.picture(img, cancel)?;
                        let label = pictures.name(id);
                        write!(out, " /{label} Do ")?;
                    } else {
                        out.extend_from_slice(&src[paint.clone()]);
                    }
                    out.extend_from_slice(&src[paint.end..r.end]);
                    if transform {
                        out.extend_from_slice(b" Q ");
                    }
                }
                #[cfg(feature = "fonts")]
                Target::Text { .. } => match changes.text {
                    Some(Action::Text(bytes)) => out.extend_from_slice(bytes),
                    #[cfg(all(feature = "arabic", feature = "cjk"))]
                    Some(Action::Reflow(block)) => block.write(self, page, site, &mut out)?,
                    _ => return Err(Error::Pdf("texto pendiente")),
                },
            }
            if out.len() > self.stream_budget {
                return Err(Error::Limit("contenido editado"));
            }
        }
        out.extend_from_slice(&src[cursor..]);
        Ok(Some(self.add(Dict::new(), Some(out))?))
    }
}
