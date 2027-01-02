//! Cota inferior del trabajo de formularios que llaman al mismo hijo
//! varias veces. Nombres distintos pueden apuntar al mismo objeto. Solo se
//! sigue una rama y se abandona la estimación ante cualquier duda.
use super::*;

struct Calls {
    operations: u64,
    child: Option<Id>,
    copies: u64,
}

fn calls(bytes: &[u8], resources: &Dict) -> Option<Calls> {
    let mut cur = Cursor::new(bytes);
    let mut child = None;
    let (mut copies, mut operations, mut depth) = (0, 0, 0usize);
    loop {
        cur.skip();
        if cur.rest().is_empty() {
            break;
        }
        if cur.rest().starts_with(b"/") {
            let name = cur.name().ok()?;
            cur.expect(b"Do").ok()?;
            let objects = resources.opt("XObject")?.dict().ok()?;
            let id = objects.get(&name)?.id().ok()?;
            if child.replace(id).is_some_and(|former| former != id) {
                return None;
            }
            copies += 1;
        } else {
            let mut word = cur.word().ok()?;
            let mut n = 0;
            while centollo_syntax::number(word).is_ok() {
                n += 1;
                word = cur.word().ok()?;
            }
            match (word, n) {
                (b"q", 0) => depth += 1,
                (b"Q", 0) => depth = depth.checked_sub(1)?,
                (b"cm", 6) | (b"re", 4) | (b"f" | b"F" | b"f*", 0) => (),
                _ => return None,
            }
        }
        operations += 1;
    }
    (depth == 0).then_some(Calls {
        operations,
        child,
        copies,
    })
}

impl Draw<'_> {
    // Solo se cuentan los niveles que se interpretan directamente sobre el
    // padre. Un grupo aislado o una capa invisible podrían saltarse un hijo.
    fn repetitions(&self, id: Id) -> Option<Calls> {
        let object = self.memory.object(self.doc, id).ok()?;
        let d = object.value.dict().ok()?;
        if d.opt("Subtype")?.name().ok()? != b"Form"
            || d.opt("OC").is_some()
            || d.opt("Matrix").is_some()
            || self.memory.is_broken(id)
            || object.stream.as_ref()?.len() > 2048
        {
            return None;
        }
        if let Some(group) = d.opt("Group") {
            let group = group.dict().ok()?;
            if group.len() != 1 || group.opt("S")?.name().ok()? != b"Transparency" {
                return None;
            }
        }
        let [x, y, a, b] = d.opt("BBox")?.rectangle().ok()?;
        if x == a || y == b {
            return None;
        }
        let resources = d.opt("Resources")?.dict().ok()?;
        let source = self.doc.stream(id, &object, "formulario").ok()?;
        let bytes = filters::decode(d, &source, 2048).ok()?;
        calls(&bytes, resources)
    }

    pub(super) fn check_copies(&self, mut id: Id) -> Result<()> {
        let mut left = self
            .doc
            .options()
            .operations
            .saturating_sub(self.stats.operations);
        let mut count = 1u64;
        let mut seen = BTreeSet::new();
        while seen.len() < 32 && seen.insert(id) {
            if (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            let Some(calls) = self.repetitions(id) else {
                break;
            };
            let used = count
                .checked_mul(calls.operations)
                .ok_or(Error::Limit("operaciones"))?;
            left = left.checked_sub(used).ok_or(Error::Limit("operaciones"))?;
            let Some(child) = calls.child else { break };
            count = count.saturating_mul(calls.copies);
            id = child;
        }
        Ok(())
    }
}
