//! Dibujo de las funciones que iteran un mapa.
//!
//! Un píxel puede costar un paso o miles, y los caros están juntos. Los hilos
//! toman cuadros pequeños de una cola común y cada uno los encadena en un solo
//! flujo de órbitas: todos acaban casi a la vez y ninguno deja huecos entre
//! cuadros.
use super::super::calc::repeat::Zones;
use super::*;
use std::cell::RefCell;

/// Lado de los cuadros en los que se busca un valor común, y del menor.
const TILE: usize = 16;
const SMALL: usize = 4;
/// Ancho de lo que toma un hilo cada vez.
const WIDE: usize = 4 * TILE;
const AREA: usize = TILE * WIDE;

/// Trozo de la imagen: su esquina y sus filas.
struct Cell<'a> {
    corner: [usize; 2],
    rows: Vec<&'a mut [[u8; 4]]>,
}
fn cells(output: &mut [[u8; 4]], width: usize) -> Vec<Cell<'_>> {
    let mut cells = Vec::with_capacity(output.len().div_ceil(AREA));
    for (i, band) in output.chunks_mut(width * TILE).enumerate() {
        let first = cells.len();
        cells.extend((0..width).step_by(WIDE).map(|x| Cell {
            corner: [x, i * TILE],
            rows: Vec::with_capacity(TILE),
        }));
        for row in band.chunks_mut(width) {
            for (cell, part) in cells[first..].iter_mut().zip(row.chunks_mut(WIDE)) {
                cell.rows.push(part);
            }
        }
    }
    cells
}

impl Area<'_> {
    /// Pinta la imagen entera. Falso si la función no es de estas.
    pub(super) fn orbits(
        &self,
        func: &Function,
        jobs: usize,
        output: &mut [[u8; 4]],
    ) -> Result<bool> {
        let Some((program, Some(repeated))) = func.program() else {
            return Ok(false);
        };
        let outputs = func.range().len();
        if func.domain().len() != 2 || !repeated.streams(outputs) {
            return Ok(false);
        }
        let zones = repeated.zones(program, outputs);
        let queue = std::sync::Mutex::new(cells(output, self.grid.width).into_iter());
        everywhere(jobs, &|| {
            let _stage = stage(Stage::Shade);
            // Los cuadros de este hilo. El número de una muestra dice en cuál
            // está y dónde.
            let taken = RefCell::new(Vec::new());
            let mut failed = None;
            let mut inputs = Vec::with_capacity(AREA);
            let mut next = || {
                while inputs.is_empty() {
                    let mut cell = queue.lock().ok()?.next()?;
                    let mut taken = taken.borrow_mut();
                    let base = taken.len() * AREA;
                    if let Err(error) =
                        self.open(func, zones.as_ref(), &mut cell, base, &mut inputs)
                    {
                        failed = Some(error);
                        return None;
                    }
                    taken.push(cell);
                }
                inputs.pop()
            };
            // Casi todos los píxeles de una zona comparten el resultado.
            let mut last = ([f64::NAN; 4], [0; 4]);
            let mut done = |k: usize, value: [f64; 4]| {
                if last.0 != value {
                    last = (value, func.color(self.tone, value)?);
                }
                let place = k % AREA;
                taken.borrow_mut()[k / AREA].rows[place / WIDE][place % WIDE] = last.1;
                Ok(())
            };
            let result = repeated.stream(program, outputs, &mut next, &mut done, self.stop);
            match failed {
                Some(error) => Err(error),
                None => result.unwrap_or(Err(Error::Render)),
            }
        })?;
        Ok(true)
    }
    /// Pinta lo que se sabe de un cuadro y anota las demás muestras.
    fn open(
        &self,
        func: &Function,
        zones: Option<&Zones>,
        cell: &mut Cell,
        base: usize,
        inputs: &mut Vec<(usize, Point)>,
    ) -> Result<()> {
        let mut known = [false; AREA];
        if let Some(zones) = zones {
            self.tiles(zones, func, cell, &mut known)?;
        }
        let [left, top] = cell.corner;
        for (y, row) in cell.rows.iter().enumerate() {
            let points = func.points(&self.grid, (top + y) * self.grid.width + left);
            for (x, point) in points.take(row.len()).enumerate() {
                let place = y * WIDE + x;
                if let Some(point) = point.filter(|_| !known[place]) {
                    inputs.push((base + place, point));
                }
            }
        }
        Ok(())
    }
    /// Pinta de una vez los cuadros en los que toda la función vale lo mismo.
    /// Anota sus píxeles en `known`.
    fn tiles(
        &self,
        zones: &Zones,
        func: &Function,
        cell: &mut Cell,
        known: &mut [bool; AREA],
    ) -> Result<()> {
        let [left, top] = cell.corner;
        let (w, h) = (
            cell.rows.first().map_or(0, |row| row.len()),
            cell.rows.len(),
        );
        // Cuadros por probar: esquina y tamaño.
        let first = (0..w).step_by(TILE);
        let mut list: Vec<_> = first.map(|x| [x, 0, TILE.min(w - x), h]).collect();
        while let Some([x, y, wide, high]) = list.pop() {
            let corners = [[0, 0], [wide - 1, 0], [0, high - 1], [wide - 1, high - 1]];
            let corners = corners.map(|[i, j]| {
                let place = (top + y + j) * self.grid.width + left + x + i;
                func.points(&self.grid, place).next().flatten()
            });
            // El dominio es convexo: si están las esquinas, están todos.
            if let [Some(a), Some(b), Some(c), Some(d)] = corners {
                // El recorte al dominio de la función no los saca de esta caja.
                let ends = [0, 1].map(|k| {
                    let values = [a[k], b[k], c[k], d[k]];
                    let low = values.into_iter().fold(f64::INFINITY, f64::min);
                    let high = values.into_iter().fold(f64::NEG_INFINITY, f64::max);
                    [low, high]
                });
                let middle = ends.map(|[low, high]| (low + high) / 2.);
                let [across, along] = ends.map(|[low, high]| (high - low) / 2.);
                if let Some(value) = zones.uniform(middle, across.hypot(along)) {
                    let color = func.color(self.tone, value)?;
                    for (y, row) in cell.rows.iter_mut().enumerate().skip(y).take(high) {
                        row[x..x + wide].fill(color);
                        known[y * WIDE + x..][..wide].fill(true);
                    }
                    continue;
                }
            }
            if wide.min(high) > SMALL {
                let (across, down) = (wide / 2, high / 2);
                list.extend([
                    [x, y, across, down],
                    [x + across, y, wide - across, down],
                    [x, y + down, across, high - down],
                    [x + across, y + down, wide - across, high - down],
                ]);
            }
        }
        Ok(())
    }
}
