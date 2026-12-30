"""Pruebas de layers.py con fallos provocados: crates de muestra con cada
manera de nombrar un módulo, lo que no es una dependencia, lo que el programa
no sabe leer, y el propio motor con dependencias añadidas."""
from contextlib import redirect_stdout
import io
from pathlib import Path
import re
import shutil
import tempfile
import textwrap
import unittest

from layers import LAYERS, ROOT, Crate, Unreadable, cycles, judge, main

THREE = (("low",), ("mid",), ("high",))
# Un crate de tres capas: `mid` usa a `low`, y `high`, a los dos.
BASE = {
    "lib.rs": """
        pub mod native;
        pub use native::high;
    """,
    "native/mod.rs": """
        mod low;
        mod mid;
        pub mod high;
        pub use high::Top;
        pub use low::Thing;
        pub struct Document;
    """,
    "native/low.rs": """
        pub struct Thing;
        pub fn base() {}
    """,
    "native/mid.rs": """
        use super::*;
        pub fn middle() {
            low::base();
        }
    """,
    "native/high.rs": """
        use super::*;
        mod part;
        pub struct Top;
        pub const LIMIT: usize = 4;
        pub trait Shape {}
        pub fn top() {
            mid::middle();
            part::piece();
        }
    """,
    "native/high/part.rs": """
        use super::*;
        pub fn piece() -> Thing {
            low::base();
            Thing
        }
    """,
}
LOW = "pub struct Thing;\npub fn base() {}\n"
# Lo que la raíz de `native` reexporta o renombra de `high`, además de `Top`.
FORWARDS = {"native/mod.rs": BASE["native/mod.rs"] + """
        pub use high::{LIMIT, top};
        pub(crate) use high::shout;
        pub(crate) type Peak = high::Top;
    """, "native/high.rs": BASE["native/high.rs"] + """
        macro_rules! shout { () => {} }
        pub(crate) use shout;
    """}
# Un nombre con letras de fuera del ASCII, que la raíz también trae de `high`.
ACCENTS = {"native/mod.rs": BASE["native/mod.rs"] + """
        pub use high::Cañón;
    """, "native/high.rs": BASE["native/high.rs"] + """
        pub struct Cañón;
    """}
# Código válido con el que `low` depende de `high` sin que lo parezca: cada uno
# pasaba inadvertido por una regla de nombres que no era la del lenguaje.
HIDDEN = (
    # Un tipo tras `mut`, tras `for` o seguido de `:` no es una variable ni un campo.
    ("use super::*;\nfn leak(_: &mut Top) {}", {}),
    ("use super::*;\ntrait Local {}\nimpl Local for Top {}", {}),
    ("use super::*;\nfn leak(_: *const Top, _: *mut Top) {}", {}),
    ("use super::*;\nfn leak<'a>(x: &'a mut Top) -> &'a mut Top { x }", {}),
    ("use super::*;\nfn leak() where Top: Sized {}", {}),
    ("use super::*;\nfn leak() { for Top in None {} }", {}),
    # Con mayúscula, lo que sigue a `let` es una constante con la que se compara, no una variable.
    ("use super::*;\n#[deny(irrefutable_let_patterns)]\nfn leak(a: usize) { let LIMIT = a else { return }; }", FORWARDS),
    ("use super::*;\n#[deny(irrefutable_let_patterns)]\nfn leak(a: usize) { if let LIMIT = a {} }", FORWARDS),
    # Lo que se define o se importa dentro de una función solo vale en su bloque.
    ("use super::*;\nfn other() {\n    struct Top;\n    let _ = Top;\n}\nfn leak(_: &Top) {}", {}),
    ("use super::*;\nfn leak() {\n    {\n        struct Top;\n        let _ = Top;\n    }\n    let _: Top = Top;\n}", {}),
    ("use super::*;\nfn other() {\n    use std::fmt::Debug as Top;\n    fn show(_: &dyn Top) {}\n}\nfn leak(_: &Top) {}", {}),
    # Lo de un `impl` o de un `trait` no es un nombre suelto.
    ("use super::*;\nstruct S;\nimpl S {\n    fn high(&self) {}\n    fn go(&self) { high::top(); }\n}", {}),
    ("use super::*;\nstruct S;\nimpl S {\n    fn top(&self) { top(); }\n}", FORWARDS),
    ("use super::*;\ntrait Mark {\n    type Top;\n    const LIMIT: u8;\n}\nfn leak(_: &Top) {}", {}),
    ("use super::*;\nfn leak() {\n    struct S;\n    impl S {\n        fn high() {}\n    }\n    high::top();\n}", {}),
    # Una función no tapa a un módulo, ni lo hace una que se importa de fuera con su nombre.
    ("use super::*;\nfn high() {}\nfn leak() { high::top(); high(); }", {}),
    ("use super::*;\nuse std::mem::drop as high;\nfn leak() { high::top(); high(1); }", {}),
    ("use super::*;\nfn leak() { r#high::top(); }", {}),
    # Una macro, una constante comparada con `!=` y un alias de tipo que la raíz trae de `high`.
    ("use super::*;\nfn leak() { shout!(); }", FORWARDS),
    ("use super::*;\nfn leak(a: usize) -> bool { LIMIT != a }", FORWARDS),
    ("use super::*;\nfn leak(_: &Peak) {}", FORWARDS),
    # Dentro de la llamada a una macro, `:`, `let`, `mut`, `for` y `fn` pueden ser sintaxis suya,
    # y lo que parece una definición o una importación puede no serlo.
    ("use super::*;\nmacro_rules! call { ($f:ident : $v:expr) => { $f() } }\nfn leak() { call!(top: 1); }", FORWARDS),
    ("use super::*;\nmacro_rules! call { (let $f:ident) => { $f() } }\nfn leak() { call!(let top); }", FORWARDS),
    ("use super::*;\nmacro_rules! call { (mut $f:ident) => { $f() } }\nfn leak() { call!(mut top); }", FORWARDS),
    ("use super::*;\nmacro_rules! call { (for $f:ident in) => { $f() } }\nfn leak() { call!(for top in); }", FORWARDS),
    ("use super::*;\nmacro_rules! call { (fn $f:ident) => { $f() } }\nfn leak() { call!(fn top); }", FORWARDS),
    ("use super::*;\nmacro_rules! skip { ($($t:tt)*) => {} }\nskip!(struct Top;);\nfn leak(_: &Top) {}", {}),
    ("use super::*;\nmacro_rules! skip { ($($t:tt)*) => {} }\nskip!(use std::fmt::Debug as Top;);\nfn leak(_: &Top) {}", {}),
    ("use super::*;\nmacro_rules! skip { ($($t:tt)*) => {} }\nskip!(macro_rules! shout { () => {} });\nfn leak() { shout!(); }",
     FORWARDS),
    # Una macro de `macro_rules!` vale desde su definición: llamada antes, o por una ruta, es la que llega de fuera.
    ("use super::*;\nfn leak() { shout!(); }\nmacro_rules! shout { () => {} }", FORWARDS),
    ("use super::*;\nmod inner {\n    use super::*;\n    pub fn leak() { shout!(); }\n}\nmacro_rules! shout { () => {} }", FORWARDS),
    ("use super::*;\nfn other() {\n    macro_rules! shout { () => {} }\n    shout!();\n}\nfn leak() { shout!(); }", FORWARDS),
    ("use super::*;\nmacro_rules! shout { () => {} }\nfn leak() { self::shout!(); }", FORWARDS),
    # Lo que una cadena de formato toma del código: el valor, el ancho y la precisión.
    ('use super::*;\nfn leak() -> String { format!("{LIMIT}") }', FORWARDS),
    ('use super::*;\nfn leak() -> String { format!("{:>LIMIT$}", 1) }', FORWARDS),
    ('use super::*;\nfn leak() -> String { format!("{0:.LIMIT$}", 1.0) }', FORWARDS),
    ('use super::*;\nfn leak() -> String { format!(r#"{{{LIMIT:?}}}"#) }', FORWARDS),
    ('use super::*;\nfn leak() { assert!(true, "{LIMIT} de más"); }', FORWARDS),
    # Un nombre con acentos, y una cadena C cruda con comillas dentro, que no se come lo que sigue.
    ("use super::*;\nfn leak(_: &Cañón) {}", ACCENTS),
    ('use super::*;\nconst A: &std::ffi::CStr = cr#"it\'s "x"#;\nfn leak(_: &Top) {}\nconst B: &str = "fin";', {}),
)
# Código válido que no nombra a `high`, aunque use sus nombres.
OWN = (
    ("use super::*;\nstruct S;\nimpl S {\n    fn go(&self) {\n        struct Top;\n        let _ = Top;\n    }\n}", {}),
    ("use super::*;\nfn f() -> impl Sized {\n    struct Top;\n    Top\n}", {}),
    ("use super::*;\nfn f() {\n    use std::fmt::Debug as Top;\n    fn show(_: &dyn Top) {}\n}", {}),
    ("use super::*;\nfn f() {\n    struct S;\n    impl S {\n        fn high() {}\n    }\n    S::high();\n}", {}),
    ("use super::*;\nfn f(a: u8, high: u8) -> bool { a != high }", {}),
    ("use super::*;\nfn f(v: &mut [u8]) {\n    for high in v.iter_mut() {\n        *high = 1;\n    }\n"
     "    let (mut mid, ref high) = (1u8, 2u8);\n    mid += *high;\n    let _ = &mut mid;\n}", {}),
    ("use super::*;\nstatic mut high: u8 = 0;\nfn f() -> u8 { unsafe { high } }", {}),
    ("use super::*;\nunsafe extern \"C\" {\n    fn top();\n}\nfn f() { unsafe { top() } }", FORWARDS),
    ("use super::*;\nfn top() {}\nconst LIMIT: usize = 1;\nmacro_rules! shout { () => {} }\ntype Peak = Thing;\n"
     "fn f(_: &Peak) -> bool { top(); shout!(); LIMIT != 2 }", FORWARDS),
    # La macro propia, llamada después de definirla: en un bloque, y en un módulo declarado después.
    ("use super::*;\nmacro_rules! shout { () => {} }\nfn f() {\n    {\n        shout!();\n    }\n}", FORWARDS),
    ("use super::*;\nmacro_rules! shout { () => {} }\nmod inner {\n    pub fn f() { shout!(); }\n}", FORWARDS),
    # Las llaves dobles de una cadena de formato, sus argumentos con nombre y una cadena que no es de formato.
    ('use super::*;\nfn f() -> String { format!("{{LIMIT}} {0} {x} {x:>w$}", 1, x = 2, w = 3) }', FORWARDS),
    ('use super::*;\nconst S: &str = "{LIMIT} {top}";', FORWARDS),
)


class Sample(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, files):
        """Escribe el crate de muestra con esos archivos cambiados o añadidos. None quita uno."""
        shutil.rmtree(self.folder / "src", ignore_errors=True)
        for name, text in (BASE | files).items():
            if text is not None:
                path = self.folder / ("src/" + name if not name.startswith("../") else name[3:])
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(textwrap.dedent(text).lstrip("\n"), encoding="utf-8")
        return self.folder / "src"

    def found(self, files):
        return {name: sorted(others) for name, others in Crate(self.write(files)).dependencies().items()}

    def low(self, code, **files):
        """Lo que nombra `low` cuando lleva además ese código."""
        return self.found({"native/low.rs": LOW + textwrap.dedent(code)} | files)["low"]


class SeenTests(Sample):
    def test_sample(self):
        found = Crate(self.write({})).dependencies()
        self.assertEqual({name: sorted(others) for name, others in found.items()},
                         dict(low=[], mid=["low"], high=["low", "mid"]))
        self.assertEqual(judge(found, THREE), [])
        self.assertEqual(sorted(found["high"]["low"]), [("native/high/part.rs", 2, "Thing"),
                                                        ("native/high/part.rs", 3, "low::base"),
                                                        ("native/high/part.rs", 4, "Thing")])

    def test_every_way_of_naming_a_module(self):
        # Cada línea hace que `low` dependa de `high`.
        for code in (
            "use crate::native::{high as render};",
            "use crate::native::{high as render};\nfn f() { render::top(); }",
            "use crate::native::high;",
            "use crate::native::high::*;",
            "use super::high::top;",
            "use super::{high::{self, top as t}};",
            "use super::{\n    high::{\n        Top,\n    },\n};",
            "use crate::native as engine;\nfn f() { engine::high::top(); }",
            "use crate as root;\nfn f() { root::native::high::top(); }",
            "use super as up;\nfn f() { up::high::top(); }",
            "use super::super::native::high::top;",
            "use super::high as h;\nuse h::top as t;\nfn f() { t(); }",
            "pub use super::high::Top as Renamed;",
            "pub(crate) use self::super::high::Top;",
            "use super::*;\nfn f() { high::top(); }",
            "fn f() { super::high::top(); }",
            "fn f() { crate::native::high::top(); }",
            "fn f() { self::super::high::top(); }",
            "fn f() { use super::high::top; top(); }",
            "fn f(x: &super::high::Top) {}",
            "impl super::high::Shape for Thing {}",
            "struct Edit { runs: Vec<super::high::Top> }",
            "enum Edit { Rich { runs: Vec<super::high::Top> }, Plain }",
            "enum Edit { Pair(u8, super::high::Top), Plain }",
            "use super::*;\ntype Alias = high::Top;",
            "use super::*;\nfn f() -> usize { (0..high::LIMIT).len() }",
            "use super::*;\nfn f() { let all: Vec<high::Top> = Vec::new(); }",
            "mod tests {\n    use super::super::high::top;\n}",
            "mod tests {\n    mod deep {\n        fn f() { super::super::super::high::top(); }\n    }\n}",
            "#[cfg(feature = \"x\")]\nfn f() { super::high::top(); }",
            "macro_rules! call { () => { $crate::native::high::top() }; }",
            # Lo que reexporta la raíz de `native`, por su nombre suelto o por la raíz.
            "use super::*;\nfn f() -> Top { Top }",
            "use super::*;\nenum Edit { Pair(u8, Top), Plain }",
            "fn f(x: &super::Top) {}",
            "use super::Top;",
            "use crate::native::Top as Peak;",
            # Y lo que reexporta la raíz del crate.
            "struct Edit { runs: Vec<crate::high::Top> }",
            "use crate::high;",
            "use crate::*;\nfn f() { high::top(); }",
        ):
            with self.subTest(code=code):
                self.assertEqual(self.low(code), ["high"])

    def test_names_follow_the_rules_of_the_language(self):
        for code, files in HIDDEN:
            with self.subTest(code=code):
                self.assertEqual(self.low(code, **files), ["high"])
        for code, files in OWN:
            with self.subTest(code=code):
                self.assertEqual(self.low(code, **files), [])
        # La llamada a una macro de otro crate, que se nombra desde `::`, también lleva piezas sueltas.
        self.assertEqual(self.low("use super::*;\nfn leak() { ::fuera::call!(let top); }", **FORWARDS), ["high"])
        self.assertEqual(self.low("use super::*;\nfn leak() { ::fuera::call!(let top); }"), [])
        # Una macro que el módulo hace suya con `use` es un nombre suyo, y quien la llama por él depende de él.
        own = {"native/mid.rs": "macro_rules! shout { () => {} }\npub(crate) use shout;\npub(crate) use shout as yell;\n"}
        self.assertEqual(self.low("fn leak() { super::mid::shout!(); super::mid::yell!(); }", **own), ["mid"])
        self.assertEqual(self.low("use super::mid::*;\nfn leak() { yell!(); }", **own), ["mid"])
        # El cuerpo de una macro cuenta para el módulo que la define.
        self.assertEqual(self.low("macro_rules! reach { () => { $crate::native::high::top() } }"), ["high"])
        # Una macro de la raíz que no nombra a ningún módulo no estorba, ni lo que la raíz nombra fuera de una.
        root = {"native/mod.rs": BASE["native/mod.rs"] + "macro_rules! plain { ($a:expr) => { Document } }\nfn f() { high::top(); }\n"}
        self.assertEqual(self.low("fn f() { plain!(1); }", **root), [])
        # Un alias de tipo es otro nombre de lo que hay a su derecha: se depende de los dos.
        self.assertEqual(self.low("fn leak(_: &super::mid::Peak) {}",
                                  **{"native/mid.rs": "pub type Peak = Vec<super::high::Top>;\n"}), ["high", "mid"])

    def test_reexports_and_files(self):
        # Por un módulo intermedio que reexporta: se depende de los dos.
        self.assertEqual(self.low("fn f(x: super::mid::Peak) {}",
                                  **{"native/mid.rs": "pub use super::high::Top as Peak;\n"}), ["high", "mid"])
        self.assertEqual(self.low("use crate::{native::{mid::middle, high::Top}};"), ["high", "mid"])
        # Desde un submódulo en su archivo, y desde uno en una carpeta con mod.rs.
        self.assertEqual(self.low("mod inner;", **{"native/low/inner.rs": "use super::super::high::top;\n"}), ["high"])
        self.assertEqual(self.low("mod inner;", **{"native/low/inner/mod.rs": "mod deep;\n",
                                                   "native/low/inner/deep.rs": "use super::super::*;\n"
                                                                               "use super::super::super::high;\n"}), ["high"])
        self.assertEqual(self.found({"native/low.rs": None, "native/low/mod.rs": LOW + "mod inner;\n",
                                     "native/low/inner.rs": "fn f() { super::super::high::top(); }\n"})["low"], ["high"])
        # Lo que trae include!, junto al archivo o desde la carpeta del crate.
        self.assertEqual(self.low('include!("fragment.inc");',
                                  **{"native/fragment.inc": "fn g() { super::high::top(); }\n"}), ["high"])
        self.assertEqual(self.low('mod support {\n    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mod.rs"));\n}',
                                  **{"../tests/support/mod.rs": "fn g() { crate::native::high::top(); }\n"}), ["high"])
        # Un módulo declarado dos veces, cada una con su configuración: cuentan las dos.
        self.assertEqual(self.found({"native/mod.rs": BASE["native/mod.rs"] + "#[cfg(x)]\nmod low {\n    use super::high::top;\n}\n"}
                                    )["low"], ["high"])

    def test_what_is_not_a_dependency(self):
        for code in (
            "// super::high::top()\n/* use super::high; /* anidado */ crate::native::high::top */\n/// high::top\n//! mid::middle",
            'const A: &str = "use super::high; high::top()";\nconst B: &str = r#"super::high "y" high::top"#;\n'
            "const C: char = '\"';\nconst D: &[u8] = b\"super::high\";\nconst E: char = '\\'';\nuse super::*;\n",
            # Una variable, un campo, un método o un parámetro que se llaman como un módulo.
            "use super::*;\nfn f() -> u8 { let high = 1; let mut mid = high + 1; mid += high; mid }",
            "use super::*;\nstruct S { high: u8 }\nfn f(s: S) -> u8 { s.high }\nfn g(high: u8) -> S { S { high } }",
            "use super::*;\nfn f(x: Thing) { x.high(); x.high::<true>(); x.mid.high::<u8>(1); }",
            "use super::*;\nfn f() { for high in 0..3 { let _ = high; } let c = |mid: u8| mid; }",
            # Lo que el módulo define tapa lo que le llega con `*`.
            "use super::*;\nfn high() {}\nfn g() { high(); }",
            "use super::*;\nstruct Top;\nfn f() -> Top { Top }",
            "use super::*;\nmod high {\n    pub fn top() {}\n}\nfn f() { high::top(); }",
            "use super::*;\nfn f() { struct Top; let _ = Top; }",
            "use super::*;\nenum Kind { Top, Other(u8), Last { n: u8 } }\nfn f() -> Kind { Kind::Top }",
            "use super::*;\nuse Kind::*;\nenum Kind { Peak }\nfn f() -> Kind { Peak }",
            # Y lo que importa de fuera, también.
            "use std::collections::BTreeMap as high;\nfn f() { let _ = high::<u8, u8>::new(); }",
            "use super::*;\nuse std::fmt::Debug as Top;\nfn f(x: &dyn Top) {}",
            "use super::*;\nfn f() { ::high::top(); <Thing as ::high::Shape>::go(); }",
            # Otras cosas que llevan rutas o nombres.
            "pub(in crate::native::low) fn f() {}\npub(super) fn g() {}\npub(crate) fn h() {}\npub(self) fn i() {}",
            "use super::*;\nfn f<'a, T: Clone>(x: &'a T) -> &'a T { x }\nfn g() -> Self { todo!() }",
            "use super::*;\n#[derive(Clone)]\n#[cfg(any(high, feature = \"mid\"))]\n#[doc = \"super::high::top\"]\nstruct S;",
            "use super::*;\nfn f() { let top = 1; let piece = top; let _ = (piece, Thing, base()); }",
        ):
            with self.subTest(code=code):
                self.assertEqual(self.low(code), [])
        # Lo propio no es una dependencia, se nombre como se nombre.
        self.assertEqual(self.found({"native/high/part.rs": "use crate::native::high::{self as me, Top};\n"
                                                            "fn f() -> Top { me::top(); super::top(); crate::high::Top }\n"}
                                    )["high"], ["mid"])


class JudgeTests(Sample):
    def problems(self, files, layers=THREE):
        return judge(Crate(self.write(files)).dependencies(), layers)

    def test_layers(self):
        # Hacia arriba: incumple la capa y cierra un ciclo.
        problems = self.problems({"native/low.rs": LOW + "use crate::native::{high as render};\n"})
        self.assertEqual(problems, ["`low`, de la capa 0, depende de `high`, de la capa 2:\n"
                                    "    native/low.rs:3: crate::native::high",
                                    "Ciclo: `high` → `low` → `high`"])
        # A la misma capa, sin ciclo.
        self.assertEqual(self.problems({}, (("low", "mid"), ("high",))),
                         ["`mid`, de la capa 0, depende de `low`, de la capa 0:\n    native/mid.rs:3: low::base"])
        # Las capas al revés: todo incumple, y no hay ciclo.
        self.assertEqual([p.split(":")[0] for p in self.problems({}, tuple(reversed(THREE)))],
                         ["`high`, de la capa 0, depende de `low`, de la capa 2",
                          "`high`, de la capa 0, depende de `mid`, de la capa 1",
                          "`mid`, de la capa 1, depende de `low`, de la capa 2"])
        # Con más de cinco sitios se dice cuántos quedan.
        many = self.problems({"native/low.rs": LOW + "fn f() { super::high::top(); }\n" * 7})
        self.assertEqual(many[0].count("\n"), 6)
        self.assertTrue(many[0].endswith("\n    y 2 más"))

    def test_modules_and_layers_have_to_match(self):
        extra = {"native/mod.rs": BASE["native/mod.rs"] + "mod extra;\n", "native/extra.rs": "pub fn more() {}\n"}
        self.assertEqual(self.problems(extra), ["`extra` no tiene capa: falta en LAYERS y en docs/arquitectura.md"])
        self.assertEqual(self.problems(extra, THREE + (("extra",),)), [])
        self.assertEqual(self.problems({}, THREE + (("extra",),)), ["LAYERS nombra `extra`, que no es un módulo de src/native"])

    def test_indirect_cycles(self):
        # Tres módulos en ronda, sin que dos se nombren entre sí.
        ring = {"native/low.rs": LOW + "use super::high::top;\n", "native/mid.rs": "pub fn middle() { super::low::base(); }\n",
                "native/high.rs": "pub fn top() { super::mid::middle(); }\n", "native/high/part.rs": None}
        found = Crate(self.write(ring)).dependencies()
        self.assertEqual({name: sorted(others) for name, others in found.items()}, dict(low=["high"], mid=["low"], high=["mid"]))
        self.assertEqual(judge(found, THREE), ["`low`, de la capa 0, depende de `high`, de la capa 2:\n"
                                               "    native/low.rs:3: super::high::top",
                                               "Ciclo: `high` → `mid` → `low` → `high`"])
        # El grafo solo: una ronda larga con un atajo, dos rondas separadas y nada que no vuelva.
        graph = dict(a={"b"}, b={"c"}, c={"d", "a"}, d={"a"}, e={"a", "f"}, f={"g"}, g={"f"}, h=set())
        self.assertEqual(cycles(graph), [["a", "b", "c", "a"], ["f", "g", "f"]])
        self.assertEqual(cycles(dict(a={"b"}, b={"c"}, c=set())), [])


class UnreadableTests(Sample):
    def test_what_it_cannot_read(self):
        for files, words in (
            ({"native/orphan.rs": "use super::high::top;\n"}, "no pertenecen a ningún módulo: native/orphan.rs"),
            ({"native/low/inner.rs": "\n"}, "no pertenecen a ningún módulo: native/low/inner.rs"),
            ({"lib.rs": "pub mod other;\n", "other.rs": "\n"}, "no pertenecen a ningún módulo"),
            ({"lib.rs": None}, "Falta"),
            ({"native/low.rs": LOW + '#[path = "otro.rs"]\nmod inner;\n', "native/otro.rs": "\n"}, "native/low.rs:3: #[path]"),
            ({"native/low.rs": LOW + "mod inner;\n"}, "native/low.rs:3: no encuentro el archivo de `mod inner;`"),
            ({"native/low.rs": LOW + "/* sin cerrar /* */\n"}, "native/low.rs:3: comentario sin cerrar"),
            ({"native/low.rs": LOW + 'const A: &str = r#"sin cerrar";\n'}, "native/low.rs:3: cadena sin cerrar"),
            ({"native/low.rs": LOW + "use super::{high;\n"}, "native/low.rs:3: declaración use que no sé leer"),
            ({"native/low.rs": LOW + "use super::high as;\n"}, "native/low.rs:3: declaración use que no sé leer"),
            ({"native/low.rs": LOW + "fn f() { g(1; }\n#[derive(Clone]\nstruct S;\n"}, "native/low.rs:4: signo sin cerrar"),
            ({"native/low.rs": LOW + "include!(file!());\n"}, "native/low.rs:3: include! que no sé seguir"),
            ({"native/low.rs": LOW + 'include!("falta.inc");\n'}, "native/low.rs:3: include! de un archivo que no existe"),
            # Lo que pone una macro al alcance de otros módulos sin que la nombren por una ruta.
            ({"native/low.rs": LOW + "#[macro_use]\nmod inner {}\n"}, "native/low.rs:3: #[macro_use]"),
            ({"native/low.rs": LOW + "#[cfg_attr(test, macro_export)]\nmacro_rules! m { () => {} }\n"},
             "native/low.rs:3: #[macro_export]"),
            # Otro nombre de la raíz del crate, que vale en todos los módulos sin importarlo.
            ({"lib.rs": BASE["lib.rs"] + "extern crate self as me;\n"}, "lib.rs:3: extern crate self"),
            # Una macro de la raíz que nombra a un módulo: quien la llame depende de él sin nombrarlo.
            ({"native/mod.rs": "macro_rules! reach { () => { $crate::native::high::top() } }\n"
                               + textwrap.dedent(BASE["native/mod.rs"])},
             "native/mod.rs:1: una macro definida fuera de los módulos con capa nombra a `high`"),
            ({"native/mod.rs": BASE["native/mod.rs"] + "macro_rules! reach { () => { { let _: Option<Top> = None; } } }\n"},
             "native/mod.rs:7: una macro definida fuera de los módulos con capa nombra a `high`"),
            ({"lib.rs": BASE["lib.rs"] + 'macro_rules! reach { ($a:expr) => { format!("{}", $crate::native::low::base()) } }\n'},
             "lib.rs:3: una macro definida fuera de los módulos con capa nombra a `low`"),
        ):
            with self.subTest(words=words):
                src = self.write(files)
                with self.assertRaises(Unreadable) as raised:
                    Crate(src)
                self.assertIn(words, str(raised.exception))
                out = io.StringIO()
                with redirect_stdout(out):
                    self.assertEqual(main(["--src", str(src)]), 2)
                self.assertIn(words, out.getvalue())


def documented(title):
    """La tabla que sigue a un título de docs/arquitectura.md: una lista de filas con sus nombres entre comillas."""
    text = (ROOT / "docs/arquitectura.md").read_text(encoding="utf-8")
    section = text[text.index(f"\n## {title}\n"):]
    table = next(block for block in section.split("\n\n") if block.startswith("|"))
    rows = [line.split("|")[1:-1] for line in table.splitlines()[2:]]
    return [[re.findall(r"`([a-z_]+)`", cell) or cell.strip() for cell in row] for row in rows]


class EngineTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.copy = Path(folder.name)
        shutil.copytree(ROOT / "src", cls.copy / "src")
        shutil.copytree(ROOT / "tests/support", cls.copy / "tests/support")

    def run_on(self, src):
        out = io.StringIO()
        with redirect_stdout(out):
            code = main(["--src", str(src)])
        return code, out.getvalue()

    def test_the_engine_respects_its_layers(self):
        code, out = self.run_on(ROOT / "src")
        self.assertEqual(code, 0, out)
        self.assertIn("se respetan las capas", out)
        self.assertEqual(self.run_on(self.copy / "src"), (code, out))

    def test_the_documentation_is_current(self):
        found = {name: sorted(others) for name, others in Crate(ROOT / "src").dependencies().items()}
        layer = {name: n for n, names in enumerate(LAYERS) for name in names}
        self.assertEqual(sorted(layer), sorted(found))
        # La tabla de dependencias de hoy: una fila por módulo que nombra a otro.
        self.assertEqual({row[0][0]: row[1] for row in documented("Dependencias entre módulos de `src/native`")},
                         {name: others for name, others in found.items() if others})
        # Y la de capas: el número, los módulos y lo que usan.
        rows = documented("Capas de `src/native`")
        self.assertEqual({name: int(row[0]) for row in rows for name in row[1]}, layer)
        for row in rows:
            for name in row[1]:
                self.assertEqual(found[name], row[2] if isinstance(row[2], list) else [], name)

    def test_provoked_failures(self):
        # Una dependencia añadida a una copia del motor, cada vez por un camino distinto.
        for file, code, words in (
            ("native/text.rs", "use crate::native::{draw as render};\n",
             ["`text`, de la capa 2, depende de `draw`, de la capa 4:", "Ciclo: `draw` → `text` → `draw`"]),
            ("native/text/arabic.rs", "fn provoked() { let _ = super::super::draw::page; }\n",
             ["`text`, de la capa 2, depende de `draw`, de la capa 4:", "native/text/arabic.rs", "Ciclo: `draw` → `text` → `draw`"]),
            ("native/color.rs", "use crate::native as engine;\nfn provoked() { engine::shade::provoked(); }\n",
             ["`color`, de la capa 2, depende de `shade`, de la capa 3:", "Ciclo: `color` → `shade` → `color`"]),
            ("native/filters.rs", "use super::*;\nfn provoked(_: &pages::Page) {}\n",
             ["`filters`, de la capa 1, depende de `pages`, de la capa 2:", "Ciclo: `filters` → `pages` → `filters`"]),
            # A través de terceros: nadie nombra a `budget` y a la vez es nombrado por él.
            ("native/budget.rs", "use super::write::SaveMode;\n",
             ["`budget`, de la capa 0, depende de `write`, de la capa 5:", "Ciclo: `budget` → `write` → `filters` → `budget`"]),
            # A la misma capa, sin ciclo.
            ("native/tiles.rs", "use super::shared::*;\n", ["`tiles`, de la capa 0, depende de `shared`, de la capa 0:", "1 incumplimientos"]),
            # Por lo que reexportan la raíz de `native` y la del crate.
            ("native/pages.rs", "use super::*;\nfn provoked(_: &TextPage) {}\n",
             ["`pages`, de la capa 2, depende de `text`, de la capa 2:", ": TextPage\n"]),
            ("native/repair.rs", "fn provoked(_: &super::Annotation) {}\n",
             ["`repair`, de la capa 2, depende de `interactive`, de la capa 3:", "super::Annotation"]),
            ("native/interactive/fields.rs", "struct Provoked {\n    mode: crate::write::SaveMode,\n}\n",
             ["`interactive`, de la capa 3, depende de `write`, de la capa 5:", "crate::write::SaveMode",
              "Ciclo: `interactive` → `write` → `interactive`"]),
            # Los tres de la revisión del 30 de diciembre: un tipo tras `&mut`, tras `for`, y con otro
            # del mismo nombre dentro de otra función.
            ("native/budget.rs", "use super::*;\n\nfn leak(_: &mut TextPage) {}\n",
             ["`budget`, de la capa 0, depende de `text`, de la capa 2:", ": TextPage\n",
              "Ciclo: `budget` → `text` → `filters` → `budget`"]),
            ("native/budget.rs", "use super::*;\n\ntrait Local {}\nimpl Local for TextPage {}\n",
             ["`budget`, de la capa 0, depende de `text`, de la capa 2:", "Ciclo: `budget` → `text` → `filters` → `budget`"]),
            ("native/budget.rs", "use super::*;\n\nfn other() {\n    struct TextPage;\n}\nfn leak(_: &TextPage) {}\n",
             ["`budget`, de la capa 0, depende de `text`, de la capa 2:", "Ciclo: `budget` → `text` → `filters` → `budget`"]),
        ):
            with self.subTest(file=file, code=code):
                path = self.copy / "src" / file
                before = path.read_text(encoding="utf-8")
                self.addCleanup(path.write_text, before, encoding="utf-8")
                path.write_text(before + code, encoding="utf-8")
                status, out = self.run_on(self.copy / "src")
                path.write_text(before, encoding="utf-8")
                self.assertEqual(status, 1, out)
                for word in words:
                    self.assertIn(word, out)
        # Un módulo nuevo que nadie ha puesto en una capa.
        root = self.copy / "src/native/mod.rs"
        before = root.read_text(encoding="utf-8")
        self.addCleanup(root.write_text, before, encoding="utf-8")
        self.addCleanup((self.copy / "src/native/nuevo.rs").unlink, missing_ok=True)
        root.write_text(before + "mod nuevo;\n", encoding="utf-8")
        (self.copy / "src/native/nuevo.rs").write_text("use super::*;\n", encoding="utf-8")
        status, out = self.run_on(self.copy / "src")
        self.assertEqual(status, 1, out)
        self.assertIn("`nuevo` no tiene capa", out)
        # Y un archivo suelto que ningún módulo declara: no se juzga nada.
        root.write_text(before, encoding="utf-8")
        status, out = self.run_on(self.copy / "src")
        self.assertEqual(status, 2, out)
        self.assertIn("no pertenecen a ningún módulo: native/nuevo.rs", out)


if __name__ == "__main__":
    unittest.main()
