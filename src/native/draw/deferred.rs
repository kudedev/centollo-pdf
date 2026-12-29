//! Rellenos pesados de una página corta. Los hilos conservados por el
//! renderizador calculan sus intervalos mientras el intérprete sigue leyendo.
//! Se aplican en su orden antes de cualquier operador que toque la superficie.
use super::*;
use centollo_raster::{Faint, GeometryBatch};
use std::collections::VecDeque;

// Por debajo de estos puntos cuesta más despertar un hilo que rellenar.
const HEAVY: usize = 256;
const QUEUE: usize = 12;
/// Trazos muy tenues que esperan para pintarse juntos.
const FAINT: usize = 4096;

struct Fill {
    work: parallel::Ticket<(Path, Option<GeometryBatch>)>,
    ink: Color,
    odd: bool,
}
/// Rellenos pesados seguidos que se dibujan al momento antes de aplazar. Un
/// relleno suelto cuesta más aparte, así que solo compensa en una serie.
pub(super) struct Patience(usize);
impl Default for Patience {
    fn default() -> Self {
        Self(2)
    }
}
impl Patience {
    const SERIES: usize = 4;
    /// Aprende de los rellenos seguidos que ha habido, también para las páginas
    /// siguientes.
    fn learn(&mut self, row: usize) {
        self.0 = match row {
            0 => self.0,
            1..Self::SERIES => (self.0 + 1).min(Self::SERIES - 1),
            _ => 0,
        };
    }
}
#[derive(Default)]
pub(super) struct Deferred {
    queue: VecDeque<Fill>,
    spare: Vec<Path>,
    /// Rellenos pesados desde el último operador que toca la superficie.
    row: usize,
    /// Rellenos pesados desde que se soltó el grupo.
    run: usize,
    /// Veces que la página ha creado el grupo para aplazar.
    starts: usize,
    /// Trazos de guiones mucho menores que un píxel. Cada uno toca muchas filas
    /// con poco trabajo, y juntos se reparten por bandas.
    faint: Vec<Faint>,
    /// Niveles de `q` abiertos desde el último operador que pudo recortar.
    levels: usize,
    /// Si se lee un flujo largo, que vuelve a necesitar el grupo enseguida.
    pub long: bool,
}

/// Operadores que solo cambian el trazado o el estado gráfico. `n` puede
/// recortar, pero antes ha pasado `W`, que no está en la lista.
fn independent(op: &[u8], args: &[Value]) -> bool {
    match op {
        b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"rg" | b"g" | b"k" | b"RG" | b"G"
        | b"K" | b"cs" | b"CS" | b"w" | b"J" | b"j" | b"M" | b"d" | b"i" | b"ri" | b"cm" => true,
        b"sc" | b"scn" | b"SC" | b"SCN" => !matches!(args.last(), Some(Value::Name(_))),
        b"n" => true,
        _ => false,
    }
}
/// Marcas de contenido. Pueden ocultar lo que sigue, no lo ya leído.
fn marking(op: &[u8]) -> bool {
    matches!(op, b"BMC" | b"BDC" | b"EMC" | b"MP" | b"DP")
}
fn construction(op: &[u8]) -> bool {
    matches!(op, b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re")
}
impl Draw<'_> {
    /// Ejecuta un operador del contenido de la página o aplaza su relleno.
    pub(super) fn apply(
        &mut self,
        pool: &mut parallel::Pool,
        op: &[u8],
        args: &[Value],
        res: &Dict,
    ) -> Result<()> {
        #[cfg(feature = "jpeg")]
        if !self.pictures.is_empty()
            && !matches!(
                op,
                b"Do" | b"q" | b"Q" | b"cm" | b"re" | b"W" | b"W*" | b"n"
            )
        {
            self.paint_pictures()?;
        }
        if !self.handoff.pieces.is_empty() && !construction(op) {
            self.end_row(pool)?;
            self.release(pool);
            if op == b"S" && args.is_empty() && self.stroke_pieces()? {
                return Ok(());
            }
            self.join_pieces()?;
        }
        if op == b"S" && args.is_empty() && self.defer_faint()? {
            return Ok(());
        }
        if !self.keeps_faint(op, args, res) {
            self.fade()?;
        }
        let heavy = matches!(op, b"f" | b"F" | b"f*") && args.is_empty() && self.heavy();
        if heavy {
            if self.defer(pool, op == b"f*")? {
                return Ok(());
            }
            self.settle()?;
        } else if self.handoff.deferred.row > 0 && !independent(op, args) {
            self.end_row(pool)?;
        }
        // Estos operadores pueden iniciar otro flujo o trabajar sobre toda la
        // superficie. Cederles el grupo completo.
        let demanding = match op {
            _ if heavy => false,
            b"Do" | b"sh" => true,
            b"gs" => (pool.len() > 0 || self.handoff.deferred.run > 0) && self.masks(res, args),
            b"S" | b"s" => self.path.many_segments(),
            b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                !self.path.short_contour() || self.state.pattern.is_some()
            }
            _ => false,
        };
        if demanding {
            self.release(pool);
        }
        #[cfg(feature = "jpeg")]
        if op == b"Do" {
            if !self.handoff.deferred.long
                && self.handoff.deferred.queue.is_empty()
                && self.queue_picture(args, res).is_some()
            {
                return Ok(());
            }
            self.paint_pictures()?;
        }
        let busy = pool.reserved(self.canvas.workers());
        let done = self.with_spare_workers(busy, |draw| draw.operator(op, args, res));
        self.forgive_operator(op, done)
    }
    /// Aplica los rellenos pendientes y da por terminada la serie.
    pub(super) fn end_row(&mut self, pool: &mut parallel::Pool) -> Result<()> {
        self.settle()?;
        pool.patience
            .learn(std::mem::take(&mut self.handoff.deferred.row));
        Ok(())
    }
    /// Suelta el grupo antes de un operador que necesita todos los puestos.
    pub(super) fn release(&mut self, pool: &mut parallel::Pool) {
        if self.handoff.deferred.long {
            pool.park(0);
        } else {
            pool.clear();
        }
        self.handoff.deferred.run = 0;
    }
    // Crear los hilos cuesta más que varios rellenos. Una página que los suelta a
    // menudo no los recupera hasta que acumula cada vez más.
    fn worth(&mut self, pool: &parallel::Pool) -> bool {
        self.handoff.deferred.row += 1;
        self.handoff.deferred.run += 1;
        if self.handoff.deferred.row <= pool.patience.0 {
            return false;
        }
        let ready = pool.len() > 0 || self.handoff.deferred.run > 4 * self.handoff.deferred.starts;
        self.handoff.deferred.starts += usize::from(pool.len() == 0 && ready);
        ready
    }
    /// Si se pinta sin mezclas sobre la página, y nada más depende de cuándo.
    fn direct(&self) -> bool {
        #[cfg(feature = "fonts")]
        if self.charproc.is_some() {
            return false;
        }
        self.plate.is_none()
            && self.recorded.is_none()
            && self.pattern_depth == 0
            && self.active.is_empty()
            && self.visible()
            && !self.extracting()
            && self.clip.is_none()
            && self.state.composite == Default::default()
            && self.state.overprint == Default::default()
    }
    /// Si el trazado actual se puede rellenar aparte y merece otro hilo.
    fn heavy(&self) -> bool {
        let blank = |s: &color::Space| s.non_marking();
        self.path.weight() >= HEAVY
            && self.path.single_contour()
            && self.canvas.workers() >= 4
            && self.state.pattern.is_none()
            && !self.state.fill_space.as_ref().is_some_and(blank)
            && self.direct()
    }
    /// Aplaza el trazo actual si sus guiones son mucho menores que un píxel.
    fn defer_faint(&mut self) -> Result<bool> {
        let state = &self.state;
        let blank = |s: &color::Space| s.non_marking();
        if state.dash.is_empty()
            || state.stroke_opacity != 1.
            || state.stroke_pattern.is_some()
            || state.stroke_space.as_ref().is_some_and(blank)
            || !self.direct()
        {
            return Ok(false);
        }
        if !self.handoff.deferred.queue.is_empty() {
            self.settle()?;
        }
        if self.handoff.deferred.faint.is_empty() {
            self.canvas.set_composite(Default::default())?;
        }
        let state = &self.state;
        let stroke = self
            .canvas
            .faint(&self.path, state.stroke, &state.stroke_style())?;
        let Some(stroke) = stroke else {
            return Ok(false);
        };
        if !stroke.is_empty() {
            self.handoff.deferred.faint.push(stroke);
        }
        self.path.clear();
        if self.handoff.deferred.faint.len() >= FAINT {
            self.fade()?;
        }
        Ok(true)
    }
    /// Si el operador no toca la superficie ni el recorte con el que se van a
    /// pintar los trazos pendientes.
    fn keeps_faint(&mut self, op: &[u8], args: &[Value], res: &Dict) -> bool {
        match op {
            b"q" => {
                self.handoff.deferred.levels += 1;
                true
            }
            b"Q" => {
                // Desde su `q` no ha habido recortes que deshacer.
                let known = self.handoff.deferred.levels > 0;
                self.handoff.deferred.levels -= usize::from(known);
                known
            }
            b"gs" => !self.masks(res, args),
            _ if independent(op, args) || marking(op) => true,
            _ => {
                self.handoff.deferred.levels = 0;
                false
            }
        }
    }
    /// Pinta los trazos tenues pendientes.
    pub(super) fn fade(&mut self) -> Result<()> {
        if !self.handoff.deferred.faint.is_empty() {
            let _stage = stage(Stage::Stroke);
            self.canvas.set_composite(Default::default())?;
            let mut list = std::mem::take(&mut self.handoff.deferred.faint);
            self.canvas.paint_faint(&list)?;
            self.canvas.set_composite(self.state.composite.clone())?;
            list.clear();
            self.handoff.deferred.faint = list;
        }
        Ok(())
    }
    fn defer(&mut self, pool: &mut parallel::Pool, odd: bool) -> Result<bool> {
        if !self.worth(pool) {
            return Ok(false);
        }
        if self.handoff.deferred.queue.is_empty() {
            self.canvas.set_composite(Default::default())?;
        }
        let budget = self.doc.options().surface_bytes.min(48 << 20) / QUEUE;
        let view = self.canvas.projection();
        let view = view.filter(|v| v.fits(&self.path, budget) && pool.ready(3));
        let Some(view) = view else {
            return Ok(false);
        };
        if self.handoff.deferred.queue.len() == QUEUE {
            self.settle_first()?;
        }
        let ink = self.state.fill;
        let path = std::mem::replace(
            &mut self.path,
            self.handoff.deferred.spare.pop().unwrap_or_default(),
        );
        let shared = pool.scratch();
        let work = pool.submit(move || {
            let _stage = stage(Stage::Geometry);
            let scratch = shared.lock().ok().and_then(|mut list| list.pop());
            let mut batch = view.chunk_in(budget, scratch.unwrap_or_default());
            let done = batch.push(&path, ink, odd, None).is_ok();
            if let Ok(mut list) = shared.lock() {
                list.push(batch.reclaim());
            }
            (path, done.then_some(batch))
        });
        let work = work.ok_or(Error::Render)?;
        self.handoff
            .deferred
            .queue
            .push_back(Fill { work, ink, odd });
        Ok(true)
    }
    fn settle_first(&mut self) -> Result<()> {
        let Some(Fill { work, ink, odd }) = self.handoff.deferred.queue.pop_front() else {
            return Ok(());
        };
        let wait = stage(Stage::Wait);
        let (mut path, batch) = work.wait().ok_or(Error::Render)?;
        wait.end();
        let _stage = stage(Stage::Fill);
        match batch {
            Some(batch) => {
                self.canvas.emit(vec![batch])?;
            }
            None => {
                let painted =
                    self.canvas
                        .fill_ink_with_cancel(&path, ink, odd, self.cancelled.as_ref());
                self.forgive(painted.map_err(Error::from))?
            }
        }
        path.clear();
        self.handoff.deferred.spare.push(path);
        Ok(())
    }
    /// Si algo detiene la lectura, puede quedar pendiente un relleno que falla.
    /// Su error es anterior y es el que se obtiene sin hilos.
    pub(super) fn settled(&mut self, result: Result<()>) -> Result<()> {
        match result {
            Err(e) if !matches!(e, Error::Cancelled) => {
                self.settle()?;
                Err(e)
            }
            result => result,
        }
    }
    /// Aplica los rellenos pendientes en orden.
    pub(super) fn settle(&mut self) -> Result<()> {
        #[cfg(feature = "jpeg")]
        self.paint_pictures()?;
        self.fade()?;
        while !self.handoff.deferred.queue.is_empty() {
            if (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            self.settle_first()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Document, Options, Renderer};
    use std::fmt::Write;
    #[allow(dead_code)]
    mod support {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));
    }

    /// Rellenos de un solo contorno con mil puntos cada uno.
    fn heavy(count: usize) -> String {
        let mut content = String::new();
        for i in 0..count {
            let mut op = "m";
            for k in 0..1000 {
                let a = k as f64 * std::f64::consts::TAU / 1000.;
                let r = 2. + (k * 7 % 11) as f64 * 0.15;
                let [x, y] = [8. + i as f64 * 0.01 + r * a.cos(), 4. + r * a.sin()];
                write!(content, "{x:.3} {y:.3} {op} ").unwrap();
                op = "l";
            }
            writeln!(content, "0 .{} 1 rg f", i % 10).unwrap();
        }
        content
    }
    fn draw(content: &str, threads: usize, side: u32) -> (Vec<u8>, Renderer) {
        draw_within(content, threads, side, Options::default().surface_bytes)
    }
    fn draw_within(
        content: &str,
        threads: usize,
        side: u32,
        surface_bytes: usize,
    ) -> (Vec<u8>, Renderer) {
        let options = Options {
            threads,
            cache_bytes: 0,
            surface_bytes,
            ..Default::default()
        };
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 16 8] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Group 5 0 R >> /ExtGState << /Plain << /LW 2 >> /Mask << /SMask << /S /Luminosity /G 5 0 R >> >> /None << /SMask /None >> >> >> >>".to_vec(),
            support::stream("", content.as_bytes()),
            support::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 16 8] /Group << /S /Transparency /CS /DeviceRGB >>",
                b"1 g 0 0 2 2 re f",
            ),
        ];
        let doc = Document::from_bytes_with(support::pdf(&objects), options).unwrap();
        let mut renderer = doc.renderer();
        let image = renderer.render(1, side).unwrap();
        (image.as_raw(), renderer)
    }

    #[test]
    fn only_operators_with_work_for_every_thread_release_the_lanes() {
        for (last, kept) in [
            ("/Plain gs", true),
            ("/None gs", true),
            ("0 0 1 1 re f", true),
            ("/Mask gs", false),
            ("/Group Do", false),
        ] {
            let content = format!("{}{last}", heavy(3));
            let (expected, serial) = draw(&content, 1, 64);
            assert_eq!(serial.retained.parsers.started, 0);
            let (image, r) = draw(&content, 4, 64);
            assert!(image == expected);
            // Otras pruebas pueden ocupar parte del cupo del proceso.
            if r.stats().max_workers == 4 {
                assert_eq!(r.retained.parsers.started, 3);
                assert_eq!(r.retained.parsers.len(), if kept { 3 } else { 0 }, "{last}");
            }
        }
    }

    #[test]
    fn lanes_released_often_need_longer_runs_to_come_back() {
        for (fills, starts) in [(2, 0), (3, 1), (4, 1), (5, 2), (9, 3), (12, 3)] {
            let content = (heavy(fills) + "/Group Do\n").repeat(8);
            let (expected, _) = draw(&content, 1, 48);
            let (image, r) = draw(&content, 4, 48);
            assert!(image == expected);
            if r.stats().max_workers == 4 {
                assert_eq!(r.retained.parsers.started, 3 * starts, "{fills}");
            }
        }
    }

    #[test]
    fn only_long_series_of_heavy_fills_are_deferred() {
        // Un rectángulo separa las series sin soltar los hilos.
        for (fills, deferred) in [(1, 0), (2, 0), (3, 1), (4, 30), (6, 46)] {
            let content = (heavy(fills) + "0 0 1 1 re f\n").repeat(8);
            let (expected, serial) = draw(&content, 1, 48);
            assert_eq!(serial.retained.parsers.submitted, 0);
            let (image, mut r) = draw(&content, 4, 48);
            assert!(image == expected);
            if r.stats().max_workers == 4 {
                assert_eq!(r.retained.parsers.submitted, deferred, "{fills}");
                // La experiencia se conserva, pero el máximo es acumulativo y
                // el segundo dibujo puede recibir menos puestos que el primero.
                r.stats.max_workers = 0;
                let next = r.render(1, 64).unwrap();
                let again = if fills >= 4 && r.stats().max_workers == 4 {
                    8 * fills
                } else {
                    0
                };
                assert_eq!(r.retained.parsers.submitted, deferred + again, "{fills}");
                assert!(next.as_raw() == draw(&content, 1, 64).0);
            }
        }
    }

    #[test]
    fn paths_that_cannot_fit_are_drawn_at_once() {
        let mut content = String::from("0 0 1 rg 1 0 m ");
        for k in 0..2000 {
            let y = if k % 2 == 0 { 8 } else { 0 };
            write!(content, "{:.3} {y} l ", 1. + k as f64 * 0.007).unwrap();
        }
        content += "f\n";
        let content = content.repeat(4);
        // A 48 px caben los cruces, pero no todos los intervalos.
        for (side, deferred) in [(32, 2), (48, 0), (600, 0)] {
            let (expected, _) = draw(&content, 1, side);
            let (image, r) = draw(&content, 4, side);
            assert!(image == expected);
            if r.stats().max_workers == 4 {
                assert_eq!(r.retained.parsers.submitted, deferred, "{side}");
            }
        }
    }

    #[test]
    fn a_fill_rejected_by_its_lane_is_drawn_in_order() {
        // El borde inferior oscila sobre una subfila. Tiene muchos más cruces de
        // los que sugiere su recorrido y no caben con tan poca memoria.
        let mut rough = String::from("1 0 0 rg 1 1.18 m ");
        for k in 0..16_000 {
            let y = if k % 2 == 0 { 1.195 } else { 1.18 };
            write!(rough, "{:.5} {y} l ", 1. + k as f64 * 0.00075).unwrap();
        }
        rough += "13 7 l 1 7 l f\n";
        let content = format!("{}{rough}{}", heavy(2), heavy(2));
        let surface = 2 << 20;
        let (expected, _) = draw_within(&content, 1, 32, surface);
        let (image, r) = draw_within(&content, 4, 32, surface);
        assert!(image == expected);
        if r.stats().max_workers == 4 {
            assert_eq!(r.retained.parsers.submitted, 3);
        }
    }

    #[test]
    fn a_small_quota_goes_back_to_an_export_that_can_use_it() {
        let content = heavy(6);
        for side in [48, 1400] {
            let (expected, _) = draw(&content, 1, side);
            for threads in [4, 12] {
                let (image, r) = draw(&content, threads, side);
                assert!(image == expected);
                if r.stats().max_workers == threads {
                    let kept = side == 48 || threads == 12;
                    assert_eq!(
                        r.retained.parsers.len(),
                        if kept { 3 } else { 0 },
                        "{side} {threads}"
                    );
                }
            }
        }
    }
}
