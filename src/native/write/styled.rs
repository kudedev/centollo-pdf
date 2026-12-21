//! Edición de listas múltiples y texto enriquecido con apariencia autónoma.
use super::super::interactive::fields::printable;
use super::*;
use std::io::Write;

#[derive(Clone, Debug, Default)]
pub struct RichRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub color: [u8; 3],
}

impl Editor {
    /// Selecciona por valor de exportación. El PDF conserva el orden de Opt.
    pub fn set_choices(&mut self, page: usize, annotation: usize, selected: &[&str]) -> Result<()> {
        if selected.len() > 256 || selected.iter().any(|s| s.len() > 4096) {
            return Err(Error::Limit("selección múltiple"));
        }
        let unique: BTreeSet<_> = selected.iter().copied().collect();
        if unique.len() != selected.len() {
            return Err(Error::Pdf("selección duplicada"));
        }
        let after = self.view.change_widget(page, annotation, |w, widget| {
            if w.field.kind != FieldKind::List
                || w.flags & (1 << 21) == 0
                || w.field.required && selected.is_empty()
                || self.view.access().is_some_and(|a| !a.copy)
            {
                return Err(Error::Unsupported("lista de selección múltiple"));
            }
            let mut positions = vec![];
            let mut values = vec![];
            let mut remaining = unique;
            for (i, c) in w.field.choices.iter().enumerate() {
                if selected.contains(&c.value.as_str()) {
                    if !remaining.remove(c.value.as_str())
                        || c.label.len() > 4096
                        || !c.label.chars().all(printable)
                    {
                        return Err(Error::Unsupported("opción ambigua o sin apariencia"));
                    }
                    positions.push(i);
                    values.push(c.value.clone());
                }
            }
            if !remaining.is_empty() {
                return Err(Error::Pdf("opción desconocida"));
            }
            Ok(Edit::Multi {
                widget,
                positions,
                values,
            })
        })?;
        self.record_form(page, annotation, after)
    }

    /// Texto latino de una sola línea en un campo con el indicador RichText.
    pub fn set_rich_text(
        &mut self,
        page: usize,
        annotation: usize,
        runs: &[RichRun],
    ) -> Result<()> {
        if runs.is_empty()
            || runs.len() > 128
            || runs
                .iter()
                .try_fold(0usize, |n, r| n.checked_add(r.text.len()))
                .is_none_or(|n| n > 4096)
        {
            return Err(Error::Limit("tramos de texto enriquecido"));
        }
        let value: String = runs.iter().map(|r| r.text.as_str()).collect();
        if !value.chars().all(printable) {
            return Err(Error::Unsupported("texto enriquecido latino"));
        }
        let after = self.view.change_widget(page, annotation, |w, widget| {
            if w.field.kind != FieldKind::Text
                || w.field.password
                || w.flags & (1 << 25) == 0
                || w.flags & ((1 << 20) | (1 << 24)) != 0
                || self.view.access().is_some_and(|a| !a.copy)
                || w.field
                    .max_length
                    .is_some_and(|n| value.chars().count() > n)
            {
                return Err(Error::Unsupported("campo de texto enriquecido"));
            }
            Ok(Edit::Rich {
                widget,
                value,
                runs: runs.to_vec(),
            })
        })?;
        self.record_form(page, annotation, after)
    }
}
pub(super) fn xhtml(runs: &[RichRun]) -> String {
    let mut body = String::from(r#"<body xmlns="http://www.w3.org/1999/xhtml"><p>"#);
    for r in runs {
        let text = r
            .text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let [red, g, b] = r.color;
        let weight = if r.bold { "bold" } else { "normal" };
        let style = if r.italic { "italic" } else { "normal" };
        body += &format!(
            r#"<span style="font-weight:{weight};font-style:{style};color:#{red:02x}{g:02x}{b:02x}">{text}</span>"#
        );
    }
    body += "</p></body>";
    body
}
impl Revision<'_> {
    pub(super) fn rich_label(
        &mut self,
        w: f64,
        h: f64,
        rotation: i32,
        runs: &[RichRun],
    ) -> Result<Id> {
        let mut fonts = Dict::new();
        let size = (h * 0.62).min(
            w * 0.9
                / runs
                    .iter()
                    .map(|r| r.text.chars().count())
                    .sum::<usize>()
                    .max(1) as f64,
        );
        let mut ops = format!(
            "q 0 0 {w} {h} re W n BT {} {} Td\n",
            w * 0.05,
            h * 0.5 - size * 0.34
        )
        .into_bytes();
        for r in runs {
            let i = usize::from(r.bold) + 2 * usize::from(r.italic);
            let font = [
                "Helvetica",
                "Helvetica-Bold",
                "Helvetica-Oblique",
                "Helvetica-BoldOblique",
            ][i];
            let key = format!("R{i}");
            // Algunos lectores de apariencias identifican las fuentes por
            // referencia. Compartir un recurso por estilo dentro del campo.
            if fonts.opt(&key).is_none() {
                let id = if i == 0 {
                    self.font()?
                } else {
                    self.base_font(font)?
                };
                put(&mut fonts, &key, Value::Ref(id));
            }
            let [red, g, b] = r.color.map(|v| v as f64 / 255.);
            write!(&mut ops, "/{key} {size} Tf {red} {g} {b} rg ")?;
            encode::value(
                &mut ops,
                &Value::Bytes(r.text.chars().map(|c| c as u8).collect()),
            )?;
            writeln!(&mut ops, " Tj")?;
        }
        ops.extend_from_slice(b"ET Q\n");
        self.add(
            fields::appearance(w, h, dict([("Font", Value::Dict(fonts))]), rotation),
            Some(ops),
        )
    }
}
