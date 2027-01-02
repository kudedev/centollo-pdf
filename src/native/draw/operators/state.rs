//! Estado gráfico: la pila y el patrón de guiones. Los demás parámetros
//! caben en una expresión y están en el reparto.
use super::*;

impl Draw<'_> {
    /// `q`: guarda el estado y el recorte.
    pub(super) fn save_state(&mut self) -> Result<()> {
        if self.stack.len() >= 512 {
            return Err(Error::Limit("estado gráfico"));
        }
        self.stack
            .push((self.state.clone(), self.canvas.snapshot_clip()));
        Ok(())
    }
    /// `Q`: recupera lo último que guardó `q` en este mismo contenido.
    pub(super) fn restore_state(&mut self) -> Result<()> {
        // Un Q de más no puede restaurar el estado de quien llamó
        // al formulario. Cada flujo anidado tiene su propia pila.
        if let Some((s, c)) = self.stack.pop() {
            self.state = s;
            self.canvas.restore_clip(c)?
        } else if !self.doc.preview() {
            return Err(Error::Pdf("Q sin q"));
        }
        Ok(())
    }
    /// `d`: patrón de guiones y su fase.
    pub(super) fn dash_pattern(&mut self, a: &[Value]) -> Result<()> {
        let [dash, phase] = a else {
            return Err(Error::Pdf("guiones"));
        };
        let dash = dash.array()?;
        if dash.len() > 4096 {
            return Err(Error::Limit("guiones"));
        }
        self.state.dash = dash
            .iter()
            .map(Value::number)
            .collect::<std::result::Result<_, _>>()?;
        self.state.phase = phase.number()?;
        Ok(())
    }
}
