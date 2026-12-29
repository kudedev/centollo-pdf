//! Los operadores de contenido (ISO 32000-2, 8.2). `Draw::operator` descarta
//! los que no tienen efecto en lo que se está leyendo y reparte los demás
//! entre sus familias, cada una en su archivo. Los de trazado y los que caben
//! en una expresión se quedan en el reparto.
use super::*;

mod color;
mod external;
mod marked;
mod paint;
mod state;
#[cfg(feature = "fonts")]
mod text;

impl Draw<'_> {
    pub(super) fn operator(&mut self, op: &[u8], a: &[Value], res: &Dict) -> Result<()> {
        // Sin efecto en un contenido que solo aporta la forma (ISO 32000-2,
        // 8.6.8).
        if self.state.colorless
            && matches!(
                op,
                b"CS"
                    | b"cs"
                    | b"SC"
                    | b"SCN"
                    | b"sc"
                    | b"scn"
                    | b"G"
                    | b"g"
                    | b"RG"
                    | b"rg"
                    | b"K"
                    | b"k"
                    | b"ri"
                    | b"sh"
            )
        {
            return Ok(());
        }
        if let Some(plate) = self.plate.as_mut()
            && plate.process(self.doc, &mut self.state, op, a, res)?
        {
            return Ok(());
        }
        #[cfg(feature = "fonts")]
        if self.fonts.extracted.is_some()
            && matches!(
                op,
                b"m" | b"l"
                    | b"re"
                    | b"h"
                    | b"c"
                    | b"v"
                    | b"y"
                    | b"f"
                    | b"F"
                    | b"f*"
                    | b"B"
                    | b"B*"
                    | b"b"
                    | b"b*"
                    | b"n"
                    | b"S"
                    | b"s"
                    | b"W"
                    | b"W*"
                    | b"sh"
            )
        {
            return Ok(());
        }
        let visible = self.visible();
        if !visible && matches!(op, b"sh" | b"Do") {
            return Ok(());
        }
        if self.recorded.is_some()
            && !matches!(
                op,
                b"q" | b"Q"
                    | b"cm"
                    | b"rg"
                    | b"g"
                    | b"k"
                    | b"sc"
                    | b"scn"
                    | b"cs"
                    | b"RG"
                    | b"G"
                    | b"K"
                    | b"SC"
                    | b"SCN"
                    | b"CS"
                    | b"re"
                    | b"m"
                    | b"l"
                    | b"h"
                    | b"w"
                    | b"f"
                    | b"F"
                    | b"s"
                    | b"S"
            )
        {
            return Err(Error::Unsupported("mosaico vectorial"));
        }
        let m = self.state.matrix;
        if matches!(
            op,
            b"Do"
                | b"sh"
                | b"f"
                | b"F"
                | b"f*"
                | b"B"
                | b"B*"
                | b"b"
                | b"b*"
                | b"Tj"
                | b"TJ"
                | b"'"
                | b"\""
        ) {
            let composite = self.state.composite.clone();
            // La sobreimpresión depende del color actual. No afecta a imágenes,
            // formularios ni sombreados, que traen los suyos.
            #[cfg(feature = "icc")]
            if !matches!(op, b"Do" | b"sh") {
                self.print_ink(false);
                if matches!(op, b"B" | b"B*" | b"b" | b"b*") {
                    self.print_ink(true);
                }
            }
            self.canvas.set_composite(if matches!(op, b"Do" | b"sh") {
                composite
            } else {
                self.state.overprint.composite(composite, false)
            })?
        }
        #[cfg(feature = "fonts")]
        if self.charproc == Some(false) {
            match op {
                b"d0" => {
                    nums::<2>(a)?;
                }
                b"d1" => {
                    nums::<6>(a)?;
                    self.state.colorless = true;
                }
                // Sin sus métricas el glifo se dibuja con sus propios colores.
                _ if self.tolerant() => {
                    self.charproc = Some(true);
                    return self.operator(op, a, res);
                }
                _ => return Err(Error::Pdf("operador inicial Type 3")),
            }
            self.charproc = Some(true);
            return Ok(());
        }
        match op {
            b"q" => self.save_state()?,
            b"Q" => self.restore_state()?,
            b"cm" => self.state.matrix = m.concat(Matrix(nums(a)?)),
            b"scn" | b"SCN" if matches!(a.last(), Some(Value::Name(_))) => {
                self.pattern_color(op, a, res)?
            }
            // Una selección vacía conserva el color del espacio actual.
            b"SC" | b"SCN" | b"sc" | b"scn" if self.doc.preview() && a.is_empty() => {}
            b"rg" | b"g" | b"k" | b"sc" | b"scn" => self.fill_color(op, a, res)?,
            b"RG" | b"G" | b"K" | b"SC" | b"SCN" => self.stroke_color(op, a, res)?,
            b"cs" | b"CS" => self.color_space(op, a, res)?,
            b"m" => self.path.begin(m.map(nums(a)?))?,
            b"l" => self.path.line(m.map(nums(a)?))?,
            b"c" => {
                let [i, j, k, l, x, y] = nums(a)?;
                self.cubic(m.map([i, j]), m.map([k, l]), m.map([x, y]))?
            }
            b"v" => {
                let [i, j, x, y] = nums(a)?;
                self.cubic(self.path.current()?, m.map([i, j]), m.map([x, y]))?
            }
            b"y" => {
                let [i, j, x, y] = nums(a)?;
                let p = m.map([x, y]);
                self.cubic(m.map([i, j]), p, p)?
            }
            b"h" => self.path.close()?,
            b"re" => self.path.rect(m, nums(a)?)?,
            b"W" | b"W*" => self.clip = Some(op == b"W*"),
            b"w" => self.line_width(only(a)?.number()?),
            b"J" => {
                self.state.cap = only(a)?
                    .uint()?
                    .try_into()
                    .map_err(|_| Error::Pdf("extremos"))?
            }
            b"j" => {
                self.state.join = only(a)?
                    .uint()?
                    .try_into()
                    .map_err(|_| Error::Pdf("uniones"))?
            }
            b"M" => self.state.miter = only(a)?.number()?,
            b"d" => self.dash_pattern(a)?,
            b"n" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"S" | b"s" => {
                self.paint_path(op, visible)?
            }
            b"Do" => self.external_object(a, res)?,
            b"ri" => self.state.set_intent(only(a)?.name()?)?,
            b"i" | b"MP" | b"DP" => {}
            b"BDC" | b"BMC" => self.begin_marked(a, res, visible)?,
            b"EMC" => self.end_marked()?,
            #[cfg(not(feature = "fonts"))]
            b"BT" | b"ET" => return Err(Error::Unsupported("texto")),
            #[cfg(feature = "fonts")]
            b"BT" | b"ET" | b"Tf" | b"Td" | b"TD" | b"Tm" | b"Tj" | b"TJ" | b"T*" | b"Tw"
            | b"Tc" | b"Ts" | b"Tz" | b"Tr" | b"TL" | b"'" | b"\"" => {
                self.text(op, a, res, m, visible)?
            }
            b"sh" => self.shade(a, res, m)?,
            #[cfg(feature = "fonts")]
            b"gs" if self.extracting() => self.extracted_state(res, only(a)?.name()?)?,
            b"gs" => {
                let name = only(a)?.name()?;
                if res.opt("ExtGState").is_some() || !self.doc.preview() {
                    self.external(res, name)?;
                } else {
                    self.stats.recovered += 1;
                }
            }
            b"BX" => self.bx_depth += 1,
            b"EX" => {
                self.bx_depth = self
                    .bx_depth
                    .checked_sub(1)
                    .ok_or(Error::Pdf("EX sin BX"))?
            }
            _ if self.bx_depth != 0 => {}
            // En vista previa tolerar una palabra suelta sin operandos.
            // No aplicar esta recuperación a delimitadores ni a datos binarios.
            _ if self.doc.preview()
                && !self.extracting()
                && a.is_empty()
                && op.len() <= 32
                && op.iter().all(u8::is_ascii_alphabetic) =>
            {
                self.stats.recovered += 1;
            }
            // Otra basura entre operadores se salta, pero se cuenta.
            _ if self.tolerant() => self.stats.recovered += 1,
            _ => return Err(Error::Unsupported("operador de contenido")),
        }
        Ok(())
    }
}
