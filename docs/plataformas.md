# Validación multiplataforma

El [flujo del motor](../.github/workflows/native.yml) comprueba Linux x86_64 y ARM64, Windows x86_64 y macOS Intel y Apple Silicon. También ejecuta las pruebas en un emulador Android x86_64 y un simulador iOS ARM64. Los resultados de estos dos trabajos corresponden al entorno simulado. Para validar el hardware hace falta una ejecución adicional en cada dispositivo físico.

El flujo usa `CARGO_PROFILE_RELEASE_LTO=off` y `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` para reducir el coste de enlazar las siete configuraciones. Para reproducir las mediciones de CI, define las dos variables en la terminal antes de compilar. El perfil de distribución conserva sus propios ajustes. Se registra el tamaño del ejecutable de prueba por plataforma. Android elimina los símbolos antes de la transferencia.

## Ejecutar en escritorio

En la raíz del repositorio, con Rust y Python 3, usa estos comandos. En Windows añade la extensión `.exe` al ejecutable y usa `python` si es el nombre disponible.

```sh
cargo test --release --locked --workspace
cargo test --release --locked --test longevity --test large_document -- --ignored --nocapture
cargo build --release --locked --example platform_probe
python3 -B checks/platform_check.py run target/release/examples/platform_probe target/frames/default
```

La prueba de capacidad crea un archivo temporal de 2816 MiB. Reserva varios GiB de almacenamiento y memoria antes de ejecutarla. La prueba de navegación abre documentos con cuatro lectores concurrentes, alterna escalas y verifica los límites de la caché.

Para comparar la misma selección de códecs desactivando la característica `simd`, guarda antes el resultado de la primera ejecución en su propia carpeta.

```sh
cargo build --release --locked --example platform_probe --no-default-features --features habitual,write,cjk,arabic,passwords,font-styles,jpeg2000,ccitt,jbig2,arena
python3 -B checks/platform_check.py run target/release/examples/platform_probe target/frames/off
python3 -B checks/platform_check.py compare target/frames/default target/frames/off --out target/frames/compare.json
```

La opción deshabilita las rutas explícitas del motor y los códecs asociados a esa característica. El compilador aún puede vectorizar otras operaciones.

## Android e iOS

Para Android en Linux o macOS, configura `ANDROID_NDK_ROOT` con la ruta del NDK, incluye `adb` en el PATH e instala el destino de Rust correspondiente. Para cada prueba usa el identificador de un dispositivo autorizado que muestre `adb devices`.

```sh
rustup target add aarch64-linux-android x86_64-linux-android
python3 -B checks/android.py --serial "$ANDROID_SERIAL" --probe target/frames/android
```

El [control Android](../checks/android.py) selecciona la ABI de 64 bits, ejecuta cada binario en una carpeta temporal del dispositivo, copia los resultados y retira esa carpeta. En macOS con Xcode y un simulador disponible, ejecuta el [control iOS](../checks/ios.py).

```sh
rustup target add --toolchain stable aarch64-apple-ios-sim
python3 -B checks/ios.py --probe target/frames/ios
```

Ambos controles incluyen las pruebas unitarias y las [trece suites de integración](../checks/device_suites.py). Para un iPhone real sigue haciendo falta una aplicación de prueba firmada y un dispositivo con acceso de desarrollo.

## GPU

La opción [`gpu`](gpu.md) tiene un trabajo propio en el flujo. En Linux instala un controlador Vulkan por software y exige que las pruebas lo usen. En macOS y Windows usa el adaptador del equipo virtual, que puede faltar, así que esos dos resultados son informativos. Con `CENTOLLO_GPU_TEST` se elige el adaptador y se obliga a usarlo.

```sh
CENTOLLO_GPU_TEST=NVIDIA cargo test --release --locked -p centollo-gpu --features noop
CENTOLLO_GPU_TEST=NVIDIA cargo test --release --locked --features gpu --test offload
```

Un adaptador por software comprueba los píxeles y la vuelta a la CPU, pero no sirve para medir el rendimiento.

## Interpretar los resultados

La [prueba de renderizado](../checks/platform_probe.rs) genera cinco PDF sintéticos con una función de tipo 4, capas con transparencia y color de proceso, texto árabe y CJK recompuesto, JPEG y JPEG 2000, y contenido Flate. Usa un trabajador, una pasada inicial y cinco mediciones de apertura y dibujo a 512 × 256 píxeles. La preparación de los PDF, la escritura de los RGB y la comparación quedan fuera del tiempo. El informe indica la mediana en microsegundos por caso y el pico de memoria del proceso en KiB cuando está disponible.

Cada carpeta contiene un informe y diez archivos RGB. El comparador comprueba que la región de 233 × 121 coincida con el recorte de cada página en (95, 53), que los casos pertenezcan a la misma versión y que la salida de cada entorno sea idéntica a la referencia. Un error muestra la diferencia media absoluta y máxima por canal. Las huellas SHA-256 quedan en el informe conjunto.

```sh
python3 -B checks/platform_check.py compare target/frames/default target/frames/android target/frames/ios --out target/frames/mobile.json
python3 -B checks/test_platform_check.py
python3 -B checks/test_regressions.py
```

En una ejecución cruzada de Linux ARM64 con QEMU, define `CENTOLLO_TEST_RUNNER` con la ruta del emulador, además del runner del destino de Cargo. Así las dos pruebas que lanzan el adaptador pueden ejecutar también sus procesos hijos. Registra la emulación por separado. Los tiempos dependen del equipo, la carga, los perfiles y el sistema. Esta comparación solo exige igualdad de píxeles en sus cinco muestras.
