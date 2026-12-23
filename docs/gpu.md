# Uso opcional de la GPU

[Inicio](../README.md) · [API](API.md) · [Rendimiento](rendimiento.md) · [Validación multiplataforma](plataformas.md)

La opción `gpu` reparte entre la CPU y la GPU una operación concreta. Los píxeles son los mismos byte a byte, porque el resultado son enteros exactos. Está fuera del perfil predeterminado y sin ella el motor no enlaza ninguna biblioteca gráfica.

## Qué se acelera

Solo los sombreados de función cuya calculadora de tipo 4 encadena miles de restos enteros por píxel. Es una construcción poco habitual. En 246 páginas de 23 PDF públicos no apareció ninguna, así que un documento corriente no gana nada con esta opción. Tampoco paga por ella, porque el dispositivo no llega a arrancar.

El resto de la página se dibuja siempre en la CPU. Las mallas, las transparencias y las imágenes grandes también se estudiaron. En la GPU algunos píxeles salían distintos o el ahorro no compensaba el arranque.

## Activarla

```toml
[dependencies]
centollo-pdf = { path = "../centollo-pdf", features = ["gpu"] }
```

```rust
use centollo_pdf::{Document, Error, native::Acceleration};

fn main() -> Result<(), Error> {
    let documento = Document::open("entrada.pdf")?;
    let mut vista = documento.renderer();
    vista.set_acceleration(Acceleration::Auto);
    let pagina = vista.render(1, 1000)?;

    let gpu = vista.acceleration_stats();
    println!("{:?} px, {} de ellos en la GPU", pagina.dimensions(), gpu.used);
    if let Some(equipo) = gpu.device {
        println!("{} con {}", equipo.name, equipo.driver);
    } else if let Some(motivo) = gpu.fallback {
        println!("Todo en la CPU: {motivo:?}");
    }
    Ok(())
}
```

| Modo | Comportamiento |
| --- | --- |
| `Auto` | Valor inicial. Usa dispositivos medidos y solo si la página da trabajo suficiente |
| `Cpu` | No consulta la GPU |
| `PreferGpu` | Acepta cualquier GPU compatible, también para dibujos pequeños. Puede ser más lento |

En `Auto` cada píxel debe necesitar al menos 4.096 restos y el dibujo, unos 8 ms de CPU. Para arrancar un dispositivo parado hacen falta 250 ms de trabajo previsto, que se pueden reunir entre varios dibujos. Mientras arranca, la CPU sigue avanzando por el otro extremo de la imagen.

`program_hits()` cuenta las funciones que no hubo que volver a analizar. Sirve con y sin GPU.

## Equipos

| Sistema | GPU y controlador | En `Auto` |
| --- | --- | --- |
| Linux | NVIDIA dedicada con su controlador propietario, Vulkan | Sí. Medida en una RTX 4090 |
| Linux | Intel integrada con Mesa, Vulkan | Sí. Medida en la de un i9-14900K |
| Linux | AMD, NVIDIA con Mesa y otras | Sin medir. Solo con `PreferGpu` |
| macOS | Apple Silicon e Intel, Metal | Sin medir. Solo con `PreferGpu` |
| Windows | Cualquiera, DirectX 12 | Sin medir. Solo con `PreferGpu` |

Un adaptador por software, como llvmpipe, solo se usa si se pide por su nombre. En iOS y Android la opción no se ha probado.

## Volver a la CPU

La vuelta es automática. Si la GPU falta, falla, tarda demasiado o devuelve algo imposible, la CPU calcula esa parte y la página termina igual. El dispositivo se reinicia hasta dos veces y después queda descartado para el resto del proceso.

Para desactivarla se puede elegir `Acceleration::Cpu` entre dos dibujos o compilar sin la opción. En `centollo-arena` basta con una variable.

```sh
CENTOLLO_GPU=cpu centollo-arena entrada.pdf 1000 salida 1
```

`CENTOLLO_GPU` admite `auto`, `cpu`, `gpu`, `require` y `only`. Con `require` el programa termina con el código 3 si la GPU no calculó nada. `only` le deja todo lo que admite y solo sirve para medir. `CENTOLLO_GPU_ADAPTER` elige el dispositivo por una parte de su nombre. Si `CENTOLLO_REPORT` contiene una ruta, se añade en ella una línea JSON por página con el dispositivo, los lotes y el motivo de la vuelta a la CPU.

## Memoria, arranque y cierre

El dispositivo es común a todos los documentos del proceso. En las pruebas arrancó en unos 130 ms con la RTX 4090 y en unos 70 ms con la integrada. En una de cada veinte ejecuciones, el controlador de NVIDIA tardó entre 0,3 y 0,6 s. La CPU dibuja mientras tanto, así que la página tardó más de lo habitual pero menos que sin GPU. En la propia tarjeta ocupó menos de 32 MiB. El ejecutable de Arena crece unos 5 MB. Los búferes se devuelven tras dos segundos sin trabajo. Con `gpu::Executor` en el ámbito, `Device::shared().trim()` los suelta antes.

La memoria del proceso crece sobre todo por los controladores, porque el cargador de Vulkan abre los de todas las GPU del equipo. Con los de NVIDIA y Mesa instalados creció unos 145 MiB al usar la RTX 4090 y 110 MiB con la integrada. Con uno solo fueron 83 y 18 MiB.

El controlador 595 de NVIDIA puede cerrar el proceso si un hilo enumera los adaptadores mientras otro crea un dispositivo. Los dispositivos del motor arrancan por turnos, pero ese turno no alcanza al programa. Si también abre Vulkan, conviene que lo haga antes, que comparta su dispositivo o que deje la GPU en otro proceso.

Al soltar el último renderizador que la usó, el hilo de la GPU sale del controlador. Si el programa va a terminar con documentos abiertos, debe detenerla antes.

```rust
use centollo_pdf::native::gpu::Device;
use std::time::Duration;

fn salir() -> ! {
    Device::stop_shared(Duration::from_secs(2));
    std::process::exit(0)
}
```

## Aportar el dispositivo

`Renderer::set_executor` acepta cualquier `gpu::Executor`. Hay tres usos previstos.

- **Elegir la GPU.** `gpu::Device::new(gpu::Choice { name, slice, .. })` abre un adaptador por su nombre. `slice` limita la duración de cada envío. Con 4 ms, una interfaz en la misma GPU no perdió ninguna imagen a 60 Hz en las pruebas.
- **Compartir la del programa.** `gpu::Choice::host` recibe el adaptador, el dispositivo y la cola que ya tiene abiertos con `wgpu` 30, reexportada como `gpu::wgpu`. El programa puede seguir usándolos desde sus hilos.
- **Otro proceso.** `gpu::Remote` y `gpu::Server` comunican el motor con un proceso que tiene la GPU. Conviene en un editor con cambios sin guardar, porque un fallo del controlador solo termina ese proceso. La opción `offload` incluye estas piezas sin enlazar `wgpu`.

`Remote::finish` y `Server::finish` esperan al mensaje que se esté escribiendo. Si el otro extremo puede dejar de leer, el programa necesita un plazo tras el que cerrar el canal. Un proceso dedicado a la GPU debe terminar por la fuerza cuando `Device::stop` devuelve falso, porque la salida normal esperaría al controlador bloqueado.

Cada lote lleva constantes y enteros. No incluye rutas, texto ni bytes del PDF. El programa de la GPU es fijo y ningún documento puede añadir código.

## Comprobar un equipo

El primer programa compara miles de muestras con la CPU sin abrir ningún PDF. Los otros dos miden páginas completas y comparan sus imágenes. Usa el mismo ejecutable para las dos variantes.

```sh
cargo run --release --locked -p centollo-gpu --features device --example gpu_probe -- NVIDIA
cargo build --release --locked --features gpu
python3 -B checks/variants.py --help
python3 -B checks/regressions.py serie.json serie.json --before C --after E
```

Para proponer un equipo en `Auto` hacen falta dos semillas, imágenes iguales y una mejora que se mantenga al retirar cualquiera de los bloques. La lista está en `crates/gpu/src/device.rs`.
