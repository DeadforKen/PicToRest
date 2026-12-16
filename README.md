# PicToRest

Visor de fotos minimalista para Windows 11. Una sola ventana, una sola foto.
El archivo original nunca se modifica.

## Instalar

1. Descarga `PicToRest-<version>-setup.exe` desde la página de Releases.
   También hay un ZIP portable con el `.exe` y el README, sin instalación.
2. Ejecuta el instalador y sigue los pasos.
3. Abre PicToRest desde el menú Inicio.

El instalador no pide permisos de administrador: instala en tu perfil.
Opcionalmente puede crear un acceso directo en el escritorio y registrar la app
para abrir fotos con el botón "Abrir con" de Windows.

Requisitos: Windows 10 u 11 de 64 bits, con una GPU compatible con Vulkan o
DirectX 12.

## Usar

- Arrastra una foto o una carpeta a la ventana. Mientras arrastras, la ventana se marca con un borde azul y el aviso "Suelta para abrir".
- Pulsa **Abrir**, la tecla `O`, o `Enter` cuando la ventana está vacía.
- Si el archivo no tiene extensión, la app mira su contenido antes de abrirlo.
- Si abres una sola foto, la app carga también las demás fotos de esa carpeta. Las flechas pasan de una a otra.
- El contador del pie (`3 / 12`) solo aparece cuando hay más de una foto.
- El título de la ventana muestra el nombre de la foto abierta.
- `←` `→` `↑` `↓` o espacio: foto anterior o siguiente. También sirven los botones `<` y `>` a los lados.
- `P`: presentación automática, una foto cada 4 segundos. `P` otra vez pausa.
- El pie muestra `▶` mientras la presentación está activa.
- Rueda del ratón o `+` `-`: acercar y alejar. Puedes bajar hasta el 10 % del tamaño ajustado para ver la foto más pequeña, centrada y sin moverse.
- Arrastrar: mover la foto. Siempre queda una parte visible.
- Doble clic: ajustar a la ventana o tamaño real.
- `F`: ajustar a la ventana.
- `1`: tamaño real. `2`: 200 %.
- `C`: recortar. Arrastra sobre la foto, `Enter` guarda una copia y `Esc` cancela. El original no cambia.
- `Supr`: mueve la foto a la papelera de Windows, después de pedir confirmación.
- `I`: datos del archivo: tamaño, carpeta, cámara, ISO y fecha.
- `H` o `F1`: ayuda. `F11`: pantalla completa.
- Clic derecho: abre el menú con **Configuración**, **Abrir ubicación del archivo**,
  copiar la ruta, datos del archivo, recortar, presentación, pantalla completa,
  mover a la papelera y salir.
- **Configuración**: ajusta los segundos de la presentación automática y activa o
  desactiva la transición suave entre fotos. Se recuerda entre sesiones.
- Las fotos se decodifican en segundo plano con prioridad para la foto visible y
  prefetch de las vecinas, sin bloquear la interfaz.
- El cambio de foto usa un fundido cruzado suave.
- `Esc`: sale de pantalla completa o cierra la app.

## Formatos

JPEG, PNG, APNG, WebP, GIF, TIFF, BMP, ICO, TGA, QOI, PNM (PBM, PGM, PPM), HDR
y RAW de cámara (DNG, CR2, CR3, NEF, ARW, ORF, RW2, RAF, PEF, SRW).
Los archivos sin firma conocida (por ejemplo TGA) se abren usando la extensión.
AVIF y HEIF muestran un aviso claro: este build no incluye su códec.

También puedes abrir un archivo o una carpeta desde la línea de comandos:

```
pictorest C:\fotos
pictorest C:\fotos\playa.jpg
```

## Compilar

Necesitas Rust estable y el compilador de Visual Studio (MSVC).

```
cargo build --release
```

El binario queda en `target\release\pictorest.exe`.

## Crear el instalador

1. Instala [Inno Setup 6](https://jrsoftware.org/isinfo.php).
2. Compila la versión release.
3. Ejecuta:

```
"C:\Program Files (x86)\Inno Setup 6\ISCC.exe" installer\pictorest.iss
```

El instalador queda en `dist\PicToRest-0.1.0-setup.exe`. Incluye asistente moderno,
idioma español e inglés, acceso directo opcional, registro opcional de
asociaciones de archivos y desinstalador limpio.

## Integración continua

`.github/workflows/build.yml` compila en GitHub Actions con Windows:

- comprueba formato, clippy y pruebas;
- compila la versión release;
- crea el instalador con Inno Setup;
- lo sube como artefacto en cada push;
- si empujas una etiqueta `v*`, publica el instalador en Releases.

Para publicar una versión:

```
git tag v0.1.0
git push origin v0.1.0
```

## Icono

`assets/icon.ico` se genera desde `assets/icon-source.png`:

```
cargo run --example make_icon
```

## Licencia

MIT. Consulta `LICENSE`.
