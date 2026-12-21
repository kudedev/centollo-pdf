//! Partición XY por las franjas sin tinta de las cajas de texto.
//! Los límites pertenecen a los glifos, incluidos los que giran en la hoja.
use super::{Run, TextPage, project};
use std::ops::Range;

pub(super) fn bounds(page: &TextPage, spans: Range<usize>, axis: usize) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for g in &page.glyphs[spans] {
        for p in g.quad {
            let [x, y] = project(p, axis);
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    b
}

// El máximo acumulado evita cortar un rótulo largo que cubre otros más cortos.
fn gap(items: &mut [Run], dimension: usize, mut min: f64) -> Option<usize> {
    items.sort_by(|a, b| {
        a.bounds[dimension]
            .total_cmp(&b.bounds[dimension])
            .then_with(|| a.bounds[1 - dimension].total_cmp(&b.bounds[1 - dimension]))
    });
    let mut right = items.first()?.bounds[dimension + 2];
    let mut index = None;
    for (i, item) in items.iter().enumerate().skip(1) {
        let distance = item.bounds[dimension] - right;
        if distance > min {
            index = Some(i);
            min = distance;
        }
        right = right.max(item.bounds[dimension + 2]);
    }
    index
}

fn cut(items: &mut [Run], em: f64, depth: u32) {
    if items.len() < 2 {
        return;
    }
    if depth < 24 {
        let rotated = items.iter().filter(|r| !r.pos.upright).count() * 5 > items.len();
        let (vertical, horizontal) = if rotated {
            (2. * em, 0.5 * em)
        } else {
            (em, em)
        };
        if let Some(i) = gap(items, 1, vertical).or_else(|| gap(items, 0, horizontal)) {
            let (left, right) = items.split_at_mut(i);
            cut(left, em, depth + 1);
            cut(right, em, depth + 1);
            return;
        }
    }
    items.sort_by(|a, b| {
        a.bounds[1]
            .total_cmp(&b.bounds[1])
            .then_with(|| a.bounds[0].total_cmp(&b.bounds[0]))
    });
}

// Usar la escala típica de la hoja. Un rótulo de tamaño minúsculo, por
// ejemplo un número de pin invisible, no debe separar todo el esquema.
pub(super) fn diagram(page: &TextPage, runs: &mut [Run]) -> bool {
    if runs.len() < 16 {
        return false;
    }
    let short = runs.iter().filter(|r| r.spans.len() <= 12).count();
    if short * 5 < runs.len() * 3 {
        return false;
    }
    let mut sizes: Vec<f64> = runs.iter().map(|r| r.pos.em).collect();
    let em = *sizes
        .select_nth_unstable_by(runs.len() / 2, f64::total_cmp)
        .1;
    let left = runs
        .iter()
        .map(|r| r.bounds[0])
        .fold(f64::INFINITY, f64::min);
    let right = runs
        .iter()
        .map(|r| r.bounds[2])
        .fold(f64::NEG_INFINITY, f64::max);
    // Las leyendas de un plano pueden ocupar buena parte del ancho.
    // Una línea casi tan ancha como la página o una cuadrícula con pocas
    // alineaciones en X favorecen la lectura normal por filas.
    if right - left < 20. * em
        || runs
            .iter()
            .any(|r| r.bounds[2] - r.bounds[0] > (right - left) * 0.75)
    {
        return false;
    }
    let mut anchors = Vec::<f64>::new();
    for r in runs.iter() {
        // Un formulario puede pintar aparte el signo que cierra cada
        // etiqueta. Esos signos no constituyen columnas de contenido.
        if !r.text(page).chars().any(char::is_alphanumeric) {
            continue;
        }
        let x = r.bounds[0];
        if anchors.iter().all(|l| (l - x).abs() > em) {
            anchors.push(x);
            if anchors.len() >= 6 {
                break;
            }
        }
    }
    if anchors.len() < 6 {
        return false;
    }
    cut(runs, em, 0);
    true
}

// Sin líneas base coincidentes, exigir varios renglones largos por lado,
// solapamiento vertical y un canal desocupado de arriba abajo. Un título
// que atraviese el centro invalida el corte.
fn staggered(runs: &[Run], section: &mut [Range<usize>]) -> bool {
    if section.len() < 6
        || section
            .iter()
            .any(|b| b.len() != 1 || !runs[b.start].pos.upright)
    {
        return false;
    }
    let mut left = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut unit = 0_f64;
    for line in section.iter() {
        let r = &runs[line.start];
        left = left.min(r.bounds[0]);
        right = right.max(r.bounds[2]);
        unit = unit.max(r.pos.em);
    }
    // El canal entre columnas asimétricas puede quedar lejos del centro.
    let mut boxes: Vec<_> = section.iter().map(|s| runs[s.start].bounds).collect();
    boxes.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut end = left;
    let mut widest = 2. * unit;
    let mut split = None;
    for b in boxes {
        if b[0] - end > widest {
            widest = b[0] - end;
            split = Some((end + b[0]) * 0.5);
        }
        end = end.max(b[2]);
    }
    let Some(split) = split else {
        return false;
    };
    let mut first = [f64::INFINITY; 2];
    let mut last = [f64::NEG_INFINITY; 2];
    let mut count = [0; 2];
    for line in section.iter() {
        let r = &runs[line.start];
        if r.bounds[0] < split + unit && r.bounds[2] > split - unit {
            return false;
        }
        let side = usize::from(r.bounds[0] > split);
        if r.bounds[2] - r.bounds[0] > (right - left) * 0.21 {
            count[side] += 1;
            first[side] = first[side].min(r.pos.y);
            last[side] = last[side].max(r.pos.y);
        }
    }
    if count[0].min(count[1]) < 3 || last[0].min(last[1]) - first[0].max(first[1]) < unit {
        return false;
    }
    section.sort_by_key(|line| runs[line.start].bounds[0] > split);
    true
}

// Conservar el párrafo unido cuando las leyendas a su derecha ocupan
// líneas independientes. No cruzar títulos, saltos de columna ni pies.
pub(super) fn sections(runs: &[Run], mut lines: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let mut start = 0;
    while start < lines.len() {
        let mut i = start + 1;
        while i < lines.len() {
            let prev = &runs[lines[i - 1].start];
            let next = &runs[lines[i].start];
            if next.pos.y <= prev.pos.y
                || next.bounds[1] - prev.bounds[3] > prev.pos.em.max(next.pos.em)
            {
                break;
            }
            i += 1;
        }
        let section = &mut lines[start..i];
        start = i;
        // Un encabezado o pie ancho no debe unir dos columnas escalonadas.
        let wide = |line: &Range<usize>| {
            let start = &runs[line.start];
            let end = &runs[line.end - 1];
            (start.bounds[0], end.bounds[2])
        };
        let (left, right) = section
            .iter()
            .map(wide)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, r), (a, b)| {
                (l.min(a), r.max(b))
            });
        let spans = |line: &Range<usize>| {
            let (a, b) = wide(line);
            b - a > (right - left) * 0.75
        };
        let head = usize::from(section.first().is_some_and(spans));
        let tail = usize::from(section.last().is_some_and(spans));
        let end = section.len() - tail;
        if section.len() < 5 || staggered(runs, &mut section[head..end]) {
            continue;
        }
        let mut text_end = f64::NEG_INFINITY;
        let mut unit = 0_f64;
        let mut body = 0;
        for band in section.iter() {
            let first = &runs[band.start];
            let end = runs[band.end - 1].bounds[2];
            if end - first.bounds[0] > 6. * first.pos.em {
                body += 1;
                text_end = text_end.max(end);
                unit = unit.max(first.pos.em);
            }
        }
        if body < 3 {
            continue;
        }
        let caption = |band: &Range<usize>| {
            let r = &runs[band.start];
            band.len() == 1
                && r.pos.upright
                && r.pos.em < unit
                && r.bounds[0] > text_end + 2. * unit
        };
        if section.iter().filter(|b| caption(b)).count() >= 2 {
            section.sort_by_key(caption);
        }
    }
    lines
}
