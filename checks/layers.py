#!/usr/bin/env python3
"""Comprueba que los módulos de `src/native` dependen solo de capas anteriores.

Cada módulo de primer nivel de `src/native` tiene una capa, en LAYERS, y solo
puede depender de módulos de una capa anterior. `mod.rs`, la raíz, está por
encima de todos y no se juzga. Falla si un módulo depende de otro de su misma
capa o de una posterior, si hay un ciclo, directo o a través de terceros, y si
un módulo no tiene capa.

Una dependencia es una ruta escrita en el código de un módulo que acaba en
otro o pasa por él. El programa lee el crate como el compilador, hasta donde
le hace falta: sigue las declaraciones `mod` desde `src/lib.rs`, lee enteras
las declaraciones `use` (grupos, grupos anidados, alias con `as`, `self`,
`super`, `crate` y las importaciones con `*`) y resuelve con ellas cada ruta y
cada nombre suelto del código. Así ve también un módulo importado con otro
nombre, un alias del módulo padre, lo que llega por `use super::*` y lo que un
módulo reexporta de otro o renombra con `type`: quien usa `TextPage`, que la
raíz reexporta de `text`, depende de `text` aunque no lo nombre. Cuenta todas
las configuraciones a la vez, y también el código de las pruebas.

Resuelve los nombres con las reglas del lenguaje:

- Cada nombre vale en su ámbito. Lo que se define o se importa dentro de una
  función solo tapa lo de fuera en su bloque, y lo que se define dentro de un
  `impl` o de un `trait` no es un nombre suelto.
- Los tipos y los módulos, los valores y las macros son tres espacios de
  nombres. Una función que se llama como un módulo no lo tapa.
- Lo que un ámbito define tapa lo que importa por su nombre, y eso tapa lo que
  le llega con `*`. De una importación de otro crate no sabe en qué espacio
  está: si empieza por mayúscula la da por un tipo, que tapa, y si no, cuenta
  también lo que llega con `*`. Prefiere una dependencia de más.

Un nombre suelto solo deja de contar donde el lenguaje pone un nombre nuevo:
un campo o un parámetro seguido de `:`, y una variable tras `let`, `ref`,
`mut` o `for … in`. Y solo si empieza por minúscula, como pide el compilador
a las variables y a los campos: `&mut Tipo`, `impl Rasgo for Tipo` y
`where Tipo: Rasgo` son rutas.

Las macros tienen sus reglas:

- Lo que va dentro de la llamada a una macro son piezas a las que ella da el
  sentido: `let`, `mut`, `for`, `fn` o `:` pueden ser sintaxis suya. Ahí no da
  ningún nombre por declarado ni por definido: todos cuentan y ninguno tapa.
  Cuenta también lo que una cadena de formato toma del código: `{NOMBRE}`, y
  el ancho y la precisión de `{:>ANCHO$}`.
- Una macro de `macro_rules!` vale desde su definición hasta el final de su
  ámbito, también en los módulos que se declaran después dentro de él. Llamada
  antes, o por una ruta, es la que llegue por una importación. Solo es un
  nombre del módulo si este la importa con `use nombre;`.

No sigue las variables: una que se llama como una función que su módulo ve
de otro cuenta como esa función. Es otra dependencia de más, nunca de menos.

No ve lo que no pasa por una ruta: una llamada a un método o a una función
asociada, que el compilador resuelve por el tipo. Un módulo puede llamar a un
método que otro añade a `Document` sin nombrarlo. Tampoco ve el código que
escribe una macro en quien la llama: lo que nombra el cuerpo de una macro
cuenta para el módulo que la define, y quien la llama depende de él.

Hay cosas que no sigue, y si aparecen no juzga: `#[path]`; `#[macro_use]` y
`#[macro_export]`, que ponen una macro al alcance sin ruta; `extern crate
self`, que da otro nombre a la raíz; y una macro definida fuera de los módulos
con capa cuyo cuerpo nombra a uno, porque quien la llamara dependería de él
sin nombrarlo.

Uso: layers.py [--src CARPETA] [--why MÓDULO [OTRO]]

Con --why lista dónde nombra un módulo a los demás, o a otro en concreto.
Sale con 0 si se respetan las capas, con 1 si no y con 2 si no sabe leer el crate.
"""
import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ("crate", "native")
# Capas de `src/native`, de abajo arriba: las de docs/arquitectura.md.
LAYERS = (
    ("budget", "calc", "codecs", "offload", "operands", "shared", "tiles"),
    ("filters",),
    ("color", "pages", "repair", "text"),
    ("images", "interactive", "shade"),
    ("draw", "optional", "structure"),
    ("write",),
)

LEX = re.compile(r"""
    (?P<space>\s+)
  | (?P<line>//[^\n]*)
  | (?P<block>/\*)
  | (?P<raw>[bc]?r\#*")
  | (?P<text>[bc]?"(?:\\.|[^"\\])*")
  | (?P<lit>b?'(?:\\(?:u\{[^}]*\}|x..|.)|[^'\\\n])' | [0-9][0-9A-Za-z_]*)
  | (?P<life>'[^\W\d]\w*)
  | (?P<id>(?:r\#)?[^\W\d]\w*)
  | (?P<sep>::)
  | (?P<p>.)
""", re.X | re.S)
BLOCK = re.compile(r"/\*|\*/")
# Lo que una cadena de formato toma del código: `{nombre}`, y el ancho y la precisión de `{:>ancho$}`.
HOLE = re.compile(r"\{\{|\{([^{}]*)\}")
NAME = re.compile(r"[^\W\d]\w*")
TAKEN = re.compile(r"(\w+)\$")
# Palabras que no son el principio de una ruta. `crate`, `self`, `super` y `Self` sí lo son.
KEYWORDS = frozenset("""as async await break const continue dyn else enum extern false fn for if impl in let loop
    match mod move mut pub ref return static struct trait true type unsafe use where while yield""".split())
# Los tres espacios de nombres del lenguaje.
TYPES, VALUES, MACROS = "tipos", "valores", "macros"
SPACES = (TYPES, VALUES, MACROS)
# Palabras tras las que viene el nombre de lo que se define, con su espacio.
DEFINERS = dict(struct=TYPES, enum=TYPES, union=TYPES, trait=TYPES, type=TYPES, fn=VALUES, const=VALUES, static=VALUES)
# Lo que abre una llave: un módulo, un bloque con su ámbito, el cuerpo de un
# `impl` o de un `trait`, cuyos elementos no son nombres sueltos, y un bloque
# `extern`, cuyos elementos son del ámbito que lo contiene.
MODULE, BODY, ASSOC, FOREIGN = "mod", "bloque", "impl", "extern"
# Clases de ruta: la de una declaración `use` y la de una llamada a una macro.
USE, MACRO = "use", "macro"
OPENERS = (("p", "("), ("p", "["), ("p", "{"))


class Unreadable(Exception):
    """El crate tiene algo que este programa no sabe leer: su veredicto no valdría."""


def tokens(text, name):
    """Las piezas de un archivo: nombres, `::`, signos y literales, con su línea.
    Los comentarios desaparecen y de una cadena queda solo su texto."""
    out, pos, line = [], 0, 1
    while pos < len(text):
        found = LEX.match(text, pos)
        kind, end = found.lastgroup, found.end()
        if kind == "block":
            depth = 1
            while depth:
                mark = BLOCK.search(text, end)
                if not mark:
                    raise Unreadable(f"{name}:{line}: comentario sin cerrar")
                depth += 1 if mark.group() == "/*" else -1
                end = mark.end()
        elif kind == "raw":
            close = '"' + "#" * found.group().count("#")
            stop = text.find(close, end)
            if stop < 0:
                raise Unreadable(f"{name}:{line}: cadena sin cerrar")
            out.append(("text", text[end:stop], line))
            end = stop + len(close)
        elif kind == "text":
            out.append(("text", found.group()[found.group().index('"') + 1:-1], line))
        elif kind == "id":
            # Un identificador crudo conserva su marca: `r#type` no es la palabra `type`.
            out.append(("id", found.group(), line))
        elif kind in ("lit", "life", "sep", "p"):
            out.append((kind, found.group(), line))
        line += text.count("\n", pos, end)
        pos = end
    return out


def bare(name):
    """Un identificador sin la marca de crudo."""
    return name.removeprefix("r#")


class Scope:
    """Un ámbito de nombres: el de un módulo, o el de un bloque dentro de otro ámbito."""

    def __init__(self, module, parent=None):
        self.module, self.parent = module, parent
        # Lo que define, con los espacios de nombres de cada cosa: {nombre: {espacio}}.
        self.items = {}
        # Lo que importa: por su nombre o su alias, y con `*`.
        self.imports, self.globs = {}, []
        # Las rutas de cada alias de tipo: `type A = B;` es otro nombre de `B`.
        self.aliases = {}
        # Las macros de `macro_rules!` definidas hasta donde va la lectura, y, si el
        # ámbito es el de un módulo, el ámbito donde se declara: una macro vale
        # desde su definición, también en los módulos que se declaran después.
        self.textual, self.outer = set(), None


class Module:
    def __init__(self, path, folder):
        self.path, self.folder = path, folder
        self.children, self.scope = set(), Scope(self)
        # Las rutas que escribe: (segmentos, archivo, línea, clase, ámbito, si es del cuerpo de una macro).
        self.paths = []


class Crate:
    def __init__(self, src):
        self.src = Path(src)
        self.modules, self.files, self.known = {}, set(), {}
        if not (self.src / "lib.rs").is_file():
            raise Unreadable(f"Falta {self.src / 'lib.rs'}")
        self.read(self.src / "lib.rs", ("crate",), self.src)
        native = self.src / "native"
        orphans = sorted(p.relative_to(self.src).as_posix() for p in native.rglob("*.rs") if p not in self.files)
        if NATIVE not in self.modules or orphans:
            raise Unreadable("Archivos de src/native que no pertenecen a ningún módulo: " + (", ".join(orphans) or "todos"))
        self.outside()

    def module(self, path, folder):
        if path not in self.modules:
            self.modules[path] = Module(path, folder)
        return self.modules[path]

    def read(self, file, path, folder, included=0):
        """Lee un archivo como parte del módulo `path`. Sus submódulos están en `folder`."""
        if included > 8:
            raise Unreadable(f"{file}: demasiados include! encadenados")
        if not included:
            self.files.add(file)
        shown = file.relative_to(self.src).as_posix() if file.is_relative_to(self.src) else file.as_posix()
        self.scan(tokens(file.read_text(encoding="utf-8"), shown), file, shown, self.module(path, folder), included)

    def child(self, parent, name, shown, line):
        """Lee el archivo de `mod name;`."""
        for file in (parent.folder / f"{name}.rs", parent.folder / name / "mod.rs"):
            if file.is_file():
                return self.read(file, parent.path + (name,), parent.folder / name)
        raise Unreadable(f"{shown}:{line}: no encuentro el archivo de `mod {name};`")

    def include(self, toks, i, file, shown, here, included):
        """`include!(...)` trae otro archivo al módulo. Devuelve la posición que sigue."""
        end = closing(toks, i + 2, shown)
        inside = toks[i + 3:end]
        texts = [value for kind, value, _ in inside if kind == "text"]
        names = [value for kind, value, _ in inside if kind == "id"]
        if names == ["concat", "env"] and len(texts) == 2 and texts[0] == "CARGO_MANIFEST_DIR":
            target = self.src.parent / texts[1].lstrip("/")
        elif not names and len(texts) == 1:
            target = file.parent / texts[0]
        else:
            raise Unreadable(f"{shown}:{toks[i][2]}: include! que no sé seguir")
        if not target.is_file():
            raise Unreadable(f"{shown}:{toks[i][2]}: include! de un archivo que no existe, {target}")
        self.read(target, here.path, here.folder, included + 1)
        return end + 1

    def scan(self, toks, file, shown, start, included):
        """Recorre las piezas de un archivo y reparte lo que encuentra entre sus módulos y sus ámbitos."""
        toks = toks + [("end", "", toks[-1][2] if toks else 1)] * 3
        # Llaves abiertas: qué son, el ámbito de lo que se define dentro y su profundidad.
        stack = [(MODULE, start.scope, 0)]
        # Cuerpos de `enum` abiertos: profundidad de llaves y de paréntesis.
        enums, awaited, variant = [], False, False
        # Lo que abrirá la próxima llave, si no es un bloque, y el alias de tipo que se está leyendo.
        pending = alias = None
        # Hasta dónde llega la llamada a una macro que se está leyendo. Lo que hay
        # dentro son piezas a las que la macro da el sentido: ahí no se da nada por
        # definido ni por declarado, y todos los nombres cuentan.
        loose = 0
        # Y hasta dónde llega el cuerpo de la macro que se está definiendo: lo que
        # escribe ahí lo escribirá quien la llame.
        body = 0
        depth = nest = i = 0
        while toks[i][0] != "end":
            kind, value, line = toks[i]
            frame, scope, level = stack[-1]
            here = scope.module
            ahead, after = toks[i + 1], toks[i + 2]
            within = i < loose
            if kind == "p" and value == "#" and (ahead[1] == "[" or (ahead[1] == "!" and after[1] == "[")):
                end = closing(toks, i + (1 if ahead[1] == "[" else 2), shown)
                inside = toks[i + 2:end]
                if any(t[1] == "path" and inside[n + 1][1] == "=" for n, t in enumerate(inside[:-1])):
                    raise Unreadable(f"{shown}:{line}: #[path], que este programa no sigue")
                for name in ("macro_use", "macro_export"):
                    if ("id", name) in {t[:2] for t in inside}:
                        raise Unreadable(f"{shown}:{line}: #[{name}], que este programa no sigue")
                i = end + 1
            elif kind == "p" and value in "([":
                nest, i = nest + 1, i + 1
            elif kind == "p" and value in ")]":
                nest, i = nest - 1, i + 1
            elif kind == "p" and value == "{":
                depth, i = depth + 1, i + 1
                opened = BODY
                if pending and pending[1] == nest:
                    opened, pending = pending[0], None
                stack.append((opened, Scope(here, scope) if opened == BODY else scope, depth))
                if awaited:
                    enums.append((depth, nest))
                    awaited, variant = False, True
            elif kind == "p" and value == "}":
                if enums and enums[-1][0] == depth:
                    enums.pop()
                if len(stack) > 1 and level == depth:
                    stack.pop()
                depth, i = depth - 1, i + 1
            elif kind == "p" and value == ",":
                variant = bool(enums) and enums[-1] == (depth, nest)
                i += 1
            elif kind == "p" and value == ";":
                awaited, i = False, i + 1
                if pending and pending[1] == nest:
                    pending = None
                if alias and alias[3] == (depth, nest):
                    alias[0].aliases.setdefault(alias[1], []).extend(here.paths[alias[2]:])
                    alias = None
            elif kind == "sep":
                # Una ruta que no empieza aquí: `::std::…` o `<T as Trait>::…`.
                i += 1
                while toks[i][0] == "id" and toks[i + 1][0] == "sep":
                    i += 2
                i += toks[i][0] == "id"
                if calls(toks, i - 1) and i + 1 >= loose:
                    loose = closing(toks, i + 1, shown)
            elif kind != "id":
                # Dentro de una macro, una cadena puede ser de formato y tomar nombres del código.
                for name in captures(value) if kind == "text" and within else ():
                    here.paths.append(((name,), shown, line, None, scope, i < body))
                i += 1
            elif variant and enums and enums[-1] == (depth, nest) and not within:
                # El nombre de una variante, que se define aquí.
                variant, i = False, i + 1
            elif value == "mod" and ahead[0] == "id" and after[1] in (";", "{"):
                name = bare(ahead[1])
                here.children.add(name)
                scope.items.setdefault(name, set()).add(TYPES)
                self.module(here.path + (name,), here.folder / name).scope.outer = scope
                if after[1] == ";":
                    self.child(here, name, shown, line)
                else:
                    depth += 1
                    stack.append((MODULE, self.module(here.path + (name,), here.folder / name).scope, depth))
                i += 3
            elif value == "use" and ahead[1] != "<":
                found, i = use_tree(toks, i + 1, (), shown)
                if toks[i][1] != ";":
                    raise Unreadable(f"{shown}:{line}: declaración use que no sé leer")
                for segments, name, glob in found:
                    here.paths.append((segments, shown, line, USE, scope, i < body))
                    if glob:
                        scope.globs.append(segments)
                    elif name != "_":
                        # Dentro de una macro puede no ser una importación: no tapa nada.
                        scope.imports.setdefault(name or segments[-1], []).append((segments, not within))
                        # `use nombre;` hace de una macro de `macro_rules!` un nombre del módulo.
                        if len(segments) == 1 and not within and textual(scope, segments[0]):
                            scope.items.setdefault(name or segments[0], set()).add(MACROS)
                i += 1
            elif value == "macro_rules" and ahead[1] == "!" and after[0] == "id":
                if not within:
                    scope.textual.add(bare(after[1]))
                if toks[i + 3][:2] in OPENERS and i + 3 >= body:
                    body = closing(toks, i + 3, shown)
                i += 3
            elif value == "extern" and ahead[1] == "crate" and after[1] == "self":
                # Da otro nombre a la raíz del crate, que vale en todos los módulos sin importarlo.
                raise Unreadable(f"{shown}:{line}: extern crate self, que este programa no sigue")
            elif value == "include" and ahead[1] == "!" and after[1] == "(":
                i = self.include(toks, i, file, shown, here, included)
            elif value == "impl" and item_start(toks, i):
                pending, i = (ASSOC, nest), i + 1
            elif value == "extern" and "{" in (ahead[1], after[1]) and ahead[0] in ("p", "text"):
                pending, i = (FOREIGN, nest), i + 1
            elif value in DEFINERS and not within and defines(toks, i):
                # `static mut NOMBRE` lleva una palabra más.
                step = 3 if ahead[1] == "mut" else 2
                name = bare(toks[i + step - 1][1])
                # Lo de un `impl` o un `trait` no es un nombre suelto, ni lo es un parámetro constante.
                generic = value == "const" and toks[i - 1][:2] in (("p", "<"), ("p", ","))
                if frame != ASSOC and not generic and name != "_":
                    spaces = scope.items.setdefault(name, set())
                    spaces.add(DEFINERS[value])
                    if value == "struct" and constructor(toks, i + step):
                        spaces.add(VALUES)
                    if value == "type":
                        alias = (scope, name, len(here.paths), (depth, nest))
                awaited = value == "enum"
                if value == "trait":
                    pending = (ASSOC, nest)
                i += step
            elif value in KEYWORDS:
                i += 1
            else:
                segments = [value]
                while toks[i + 1][0] == "sep" and toks[i + 2][0] == "id":
                    segments.append(toks[i + 2][1])
                    i += 2
                first = i - 2 * (len(segments) - 1)
                before = toks[first - 1] if first else ("p", "", line)
                # Tras un punto es un campo o un método, salvo en un intervalo, `a..b`.
                member = before[:2] == ("p", ".") and not (first > 1 and toks[first - 2][:2] == ("p", "."))
                called = calls(toks, i)
                # Una macro de `macro_rules!` definida antes en el texto es del propio módulo o de
                # uno que lo contiene, y llamada por su nombre es ella: no hay nada que resolver.
                own = called and len(segments) == 1 and textual(scope, bare(value))
                if not member and not own and value != "Self" and (called or len(segments) > 1 or first < loose
                                                                    or not bound(toks, first)):
                    here.paths.append((tuple(map(bare, segments)), shown, line, MACRO if called else None, scope, first < body))
                if called and i + 2 >= loose:
                    loose = closing(toks, i + 2, shown)
                i += 1

    def lookup(self, scope, name, space, seen=frozenset()):
        """Lo que nombra `name` visto desde un ámbito, en un espacio de nombres: una
        lista de (módulo, módulos por los que pasa). El módulo es None si lo
        nombrado no es un módulo: entonces el que lo define va entre los de paso."""
        while scope.parent is not None and not (scope.items or scope.imports or scope.globs):
            scope = scope.parent
        first, hits = (scope, name, space), []
        if not seen and first in self.known:
            return self.known[first]
        while scope is not None:
            key = (scope, name, space)
            if key in seen:
                break
            inner, module = seen | {key}, scope.module
            if space in scope.items.get(name, ()):
                if space == TYPES and scope is module.scope and name in module.children:
                    hits.append((module.path + (name,), frozenset()))
                else:
                    trail = frozenset({module.path})
                    # Un alias de tipo es otro nombre de lo que hay a su derecha.
                    for segments, _, _, _, where, _ in scope.aliases.get(name, ()) if space == TYPES else ():
                        for place, more in self.resolve(where, segments, (TYPES,), inner)[0]:
                            trail |= more | ({place} if place else frozenset())
                    hits.append((None, trail))
                break
            sure = False
            for target, certain in scope.imports.get(name, ()):
                found, known = self.resolve(scope, target, (space,), inner)
                hits += found
                # Lo importado por su nombre tapa lo que llega con `*` si está en este espacio. De lo
                # que no se ve definido, lo que empieza por mayúscula se da por un tipo, que tapa; con
                # minúscula puede ser una función, un módulo o una macro, y no se sabe a qué tapa.
                sure = sure or (certain and (bool(found) if known else target[-1][:1].isupper()))
            for target in () if sure else scope.globs:
                for place, trail in self.resolve(scope, target, (TYPES,), inner)[0]:
                    if place is not None:
                        found = self.lookup(self.modules[place].scope, name, space, inner)
                        hits += [(p, trail | t) for p, t in found]
                        sure = sure or bool(found)
            if sure:
                break
            scope = scope.parent
        if not seen:
            self.known[first] = hits
        return hits

    def resolve(self, scope, segments, spaces, seen=frozenset()):
        """Adónde lleva una ruta escrita en un ámbito, cuyo último nombre se busca en
        esos espacios: una lista de (módulo o None, módulos por los que pasa), y si
        se sabe. No se sabe si lleva fuera del crate o a un nombre que este
        programa no ve definido; entonces la lista dice hasta dónde llegó."""
        head, rest = segments[0], segments[1:]
        path = scope.module.path
        if head == "crate":
            starts = [(("crate",), frozenset())]
        elif head in ("self", "super"):
            up = path if head == "self" else path[:-1]
            while rest and rest[0] == "super":
                up, rest = up[:-1], rest[1:]
            starts = [(up, frozenset())] if up else []
        elif head == "::":
            starts = []
        else:
            starts = [hit for space in ((TYPES,) if rest else spaces) for hit in self.lookup(scope, head, space, seen)]
        hits, known = [], bool(starts)
        for place, trail in starts:
            if place is None or not rest:
                hits.append((place, trail))
            else:
                found, sure = self.descend(place, rest, trail, spaces, seen)
                hits += found
                known = known and sure
        return hits, known

    def descend(self, place, rest, trail, spaces, seen):
        """Sigue el resto de una ruta desde un módulo, pasando por lo que importa y reexporta."""
        while True:
            module = self.modules[place]
            trail = trail | {place}
            if not rest:
                return [(place, trail)], True
            name, rest = rest[0], rest[1:]
            if name != "self":
                break
        wanted = (TYPES,) if rest else spaces
        found = [hit for space in wanted for hit in self.lookup(module.scope, name, space, seen)]
        if not found:
            # Si está en otro espacio, la ruta no lleva a nada. Si no está, hay algo que no se ve.
            other = any(self.lookup(module.scope, name, space, seen) for space in SPACES if space not in wanted)
            return ([], True) if other else ([(None, trail)], False)
        hits, known = [], True
        for inside, more in found:
            if inside is None or not rest:
                hits.append((inside, trail | more))
            else:
                deeper, sure = self.descend(inside, rest, trail | more, spaces, seen)
                hits += deeper
                known = known and sure
        return hits, known

    def dependencies(self):
        """De qué módulos de primer nivel de `src/native` depende cada uno, y dónde:
        {módulo: {otro: [(archivo, línea, ruta)]}}."""
        tops = sorted(self.modules[NATIVE].children)
        found = {top: {} for top in tops}
        for path, module in self.modules.items():
            for entry in module.paths if layered(path) else ():
                for other in self.named(entry):
                    if other != path[2] and other in found:
                        found[path[2]].setdefault(other, []).append((entry[1], entry[2], "::".join(entry[0])))
        return found

    def named(self, entry):
        """Los módulos de primer nivel de `src/native` que nombra una ruta o por los que pasa."""
        segments, _, _, kind, scope, _ = entry
        spaces = SPACES if kind == USE else (MACROS,) if kind == MACRO else (TYPES, VALUES)
        passed = set()
        for place, trail in self.resolve(scope, segments, spaces)[0]:
            # El nombre de un módulo, suelto, no es una ruta: es una variable que se llama igual.
            if len(segments) > 1 or kind == USE or place is None:
                passed |= trail | ({place} if place else frozenset())
        return sorted({path[2] for path in passed if layered(path)})

    def outside(self):
        """Una macro definida fuera de los módulos con capa no puede nombrar a uno: lo
        escribiría en su código el módulo que la llamara, y aquí no se vería."""
        for path, module in self.modules.items():
            for entry in () if layered(path) else module.paths:
                if entry[5] and self.named(entry):
                    raise Unreadable(f"{entry[1]}:{entry[2]}: una macro definida fuera de los módulos con capa nombra a "
                                     f"`{self.named(entry)[0]}`, y este programa no sigue a quien la llama")


def item_start(toks, i):
    """Si lo que hay en `i` empieza un elemento: va al principio, tras una llave o
    tras el final de otro, con atributos por medio o sin ellos. Distingue el
    `impl` que abre un bloque del que es un tipo, `impl Trait`."""
    i -= 1
    while i >= 0 and toks[i][:2] == ("p", "]"):
        depth, n = 0, i
        while n >= 0:
            if toks[n][0] == "p" and toks[n][1] in ")]}":
                depth += 1
            elif toks[n][0] == "p" and toks[n][1] in "([{":
                depth -= 1
                if not depth:
                    break
            n -= 1
        if n >= 1 and toks[n - 1][:2] == ("p", "#"):
            i = n - 2
        elif n >= 2 and toks[n - 1][:2] == ("p", "!") and toks[n - 2][:2] == ("p", "#"):
            i = n - 3
        else:
            return False
    return i < 0 or toks[i][:2] in (("p", "{"), ("p", "}"), ("p", ";"), ("id", "unsafe"), ("id", "default"))


def layered(path):
    """Si es la ruta de un módulo de primer nivel de `src/native` o de algo de dentro."""
    return path[:2] == NATIVE and len(path) > 2


def calls(toks, i):
    """Si el nombre que acaba en `i` es el de una macro a la que se llama: lo siguen
    `!` y un signo que abre. `a != b` no lo es."""
    return toks[i + 1][:2] == ("p", "!") and toks[i + 2][:2] in OPENERS


def captures(text):
    """Los nombres que una cadena de formato toma del código que la rodea."""
    names = []
    for hole in HOLE.finditer(text):
        if hole.group(1) is not None:
            argument, _, form = hole.group(1).partition(":")
            names += [name for name in (argument.strip(), *TAKEN.findall(form)) if NAME.fullmatch(name)]
    return names


def textual(scope, name):
    """Si hay una macro de `macro_rules!` con ese nombre definida antes en el texto,
    en ese ámbito o en uno que lo contiene: bloques, y módulos hasta la raíz."""
    while scope is not None:
        if name in scope.textual:
            return True
        scope = scope.parent or scope.outer
    return False


def defines(toks, i):
    """Si la palabra de `i` define el nombre que la sigue. No lo hace `const` en
    `*const T` ni en `&raw const X`, ni `union` cuando es un nombre."""
    value, ahead, after = toks[i][1], toks[i + 1], toks[i + 2]
    if ahead[0] != "id":
        return False
    if value == "static" and ahead[1] == "mut":
        return after[0] == "id" and after[1] not in KEYWORDS
    if ahead[1] in KEYWORDS:
        return False
    if value == "const" and i and toks[i - 1][:2] in (("p", "*"), ("id", "raw")):
        return False
    return value != "union" or after[1] in ("{", "<")


def constructor(toks, i):
    """Si la estructura cuyo nombre acaba antes de `i` es de tupla o no tiene
    campos: entonces su nombre es también un valor."""
    if toks[i][:2] == ("p", "<"):
        depth = 0
        while toks[i][0] != "end":
            if toks[i][0] == "p":
                depth += (toks[i][1] == "<") - (toks[i][1] == ">" and toks[i - 1][:2] != ("p", "-"))
            i += 1
            if not depth:
                break
    return toks[i][:2] in (("p", "("), ("p", ";"))


def bound(toks, i):
    """Si el nombre suelto de `i` no es una ruta, sino un nombre que se pone ahí:
    un campo o un parámetro, seguido de `:`, o una variable tras `let`, `ref`,
    `mut` o `for … in`. Todos empiezan por minúscula, como pide el compilador;
    con mayúscula es un tipo, una variante o una constante, y cuenta. `mut`
    tras `&`, `*` o un tiempo de vida es de un tipo o de una expresión."""
    name, before, behind = bare(toks[i][1]), (toks[i - 1] if i else ("p", "")), toks[i + 1]
    if not (name[0].islower() or name[0] == "_"):
        return False
    if behind[:2] == ("p", ":"):
        return True
    if before[0] != "id":
        return False
    if before[1] == "mut":
        earlier = toks[i - 2] if i > 1 else ("p", "")
        return earlier[0] != "life" and earlier[:2] not in (("p", "&"), ("p", "*"), ("id", "raw"))
    return before[1] in ("let", "ref") or (before[1] == "for" and behind[:2] == ("id", "in"))


def closing(toks, i, shown):
    """Posición del signo que cierra el que se abre en `i`."""
    depth = 0
    for n in range(i, len(toks)):
        if toks[n][0] == "p" and toks[n][1] in "([{":
            depth += 1
        elif toks[n][0] == "p" and toks[n][1] in ")]}":
            depth -= 1
            if not depth:
                return n
    raise Unreadable(f"{shown}:{toks[i][2]}: signo sin cerrar")


def use_tree(toks, i, prefix, shown):
    """Lee un árbol de `use` desde `i`: lo que importa, como (segmentos, alias, si
    es con `*`), y la posición que sigue."""
    segments, line = list(prefix), toks[i][2]
    if toks[i][0] == "sep" and not prefix:
        # `use ::nombre`: otro crate.
        segments, i = ["::"], i + 1
    while True:
        kind, value, _ = toks[i]
        if kind == "id":
            segments.append(bare(value))
            if toks[i + 1][0] == "sep":
                i += 2
                continue
            alias, i = None, i + 1
            if toks[i][:2] == ("id", "as") and toks[i + 1][0] == "id":
                alias, i = bare(toks[i + 1][1]), i + 2
            if segments[-1] == "self" and len(segments) > 1:
                segments.pop()
            return [(tuple(segments), alias, False)], i
        if value == "*" and segments:
            return [(tuple(segments), None, True)], i + 1
        if value == "{":
            found, i = [], i + 1
            while toks[i][1] != "}":
                more, i = use_tree(toks, i, segments, shown)
                found += more
                if toks[i][1] == ",":
                    i += 1
                elif toks[i][1] != "}":
                    break
            if toks[i][1] == "}":
                return found, i + 1
        raise Unreadable(f"{shown}:{line}: declaración use que no sé leer")


def cycles(found):
    """Los ciclos del grafo, uno por cada grupo de módulos que se alcanzan entre sí,
    escrito como un camino que vuelve a su principio."""
    index, low, stack, groups = {}, {}, [], []

    def visit(node):
        index[node] = low[node] = len(index)
        stack.append(node)
        for other in sorted(found[node]):
            if other not in index:
                visit(other)
                low[node] = min(low[node], low[other])
            elif other in stack:
                low[node] = min(low[node], index[other])
        if low[node] == index[node]:
            group = stack[stack.index(node):]
            del stack[stack.index(node):]
            if len(group) > 1:
                groups.append(sorted(group))

    for node in sorted(found):
        if node not in index:
            visit(node)
    out = []
    for group in sorted(groups):
        # El camino más corto que sale del primero y vuelve a él sin dejar el grupo.
        first, paths = group[0], [[group[0]]]
        while paths:
            path = paths.pop(0)
            if first in found[path[-1]] and len(path) > 1:
                out.append(path + [first])
                break
            paths += [path + [n] for n in sorted(found[path[-1]]) if n in group and n not in path]
    return out


def judge(found, layers=LAYERS):
    """Lo que incumple las capas: una lista de frases, vacía si todo está bien."""
    layer = {name: n for n, names in enumerate(layers) for name in names}
    problems = [f"`{name}` no tiene capa: falta en LAYERS y en docs/arquitectura.md" for name in found if name not in layer]
    problems += [f"LAYERS nombra `{name}`, que no es un módulo de src/native" for name in sorted(layer) if name not in found]
    for name, others in found.items():
        for other, places in sorted(others.items()):
            if name in layer and other in layer and layer[other] >= layer[name]:
                where = "".join(f"\n    {file}:{line}: {path}" for file, line, path in places[:5])
                more = f"\n    y {len(places) - 5} más" if len(places) > 5 else ""
                problems.append(f"`{name}`, de la capa {layer[name]}, depende de `{other}`, de la capa {layer[other]}:"
                                f"{where}{more}")
    problems += ["Ciclo: " + " → ".join(f"`{name}`" for name in path) for path in cycles(found)]
    return problems


def main(args=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--src", type=Path, default=ROOT / "src", help="Carpeta con lib.rs y native")
    parser.add_argument("--why", nargs="+", metavar="MÓDULO", help="Lista dónde nombra un módulo a los demás, o a otro")
    args = parser.parse_args(args)
    if hasattr(sys.stdout, "reconfigure"):
        # Una consola que no sepa escribir una flecha no puede hacer fallar la comprobación.
        sys.stdout.reconfigure(errors="replace")
    try:
        found = Crate(args.src).dependencies()
    except (Unreadable, OSError, UnicodeError, RecursionError) as error:
        print(f"No sé leer el crate: {error}")
        return 2
    if args.why:
        for other, places in sorted(found.get(args.why[0], {}).items()):
            if len(args.why) == 1 or other in args.why[1:]:
                print(f"{args.why[0]} → {other}")
                for file, line, path in places:
                    print(f"    {file}:{line}: {path}")
        return 0
    layer = {name: n for n, names in enumerate(LAYERS) for name in names}
    for name in sorted(found, key=lambda name: (layer.get(name, len(LAYERS)), name)):
        print(f"capa {layer.get(name, '?')} · {name}: {', '.join(sorted(found[name])) or '—'}")
    problems = judge(found)
    for problem in problems:
        print(problem)
    print(f"{len(found)} módulos, {sum(map(len, found.values()))} dependencias: "
          + ("se respetan las capas" if not problems else f"{len(problems)} incumplimientos"))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
