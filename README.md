# PicToRest

Visor de fotos minimalista para Windows 11. Una sola ventana, una sola foto.
El archivo original nunca se modifica.

## Instalar

1. Descarga `PicToRest-<version>-setup.exe` desde la página de Releases.
2. Ejecuta el instalador y sigue los pasos.
3. Abre PicToRest desde el menú Inicio.

El instalador no pide permisos de administrador: instala en tu perfil.
Opcionalmente puede crear un acceso directo en el escritorio y registrar la app
para abrir fotos con el botón "Abrir con" de Windows.

Requisitos: Windows 10 u 11 de 64 bits, con una GPU compatible con Vulkan o
DirectX 12.

## Usar

- Arrastra una foto a la ventana, o pulsa **Abrir** (o la tecla `O`).
- `←` `→` `↑` `↓` o espacio: foto anterior o siguiente.
- Rueda del ratón o `+` `-`: zoom.
- Arrastrar: mover la foto. Siempre queda una parte visible.
- Doble clic: ajustar a la ventana o tamaño real.
- `F`: ajustar. `1`: tamaño real.
- `I`: datos del archivo (cámara, ISO, fecha).
- `H` o `F1`: ayuda. `F11`: pantalla completa.
- `Esc`: sale de pantalla completa o cierra la app.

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

El instalador queda en `dist\PicToRest-0.1.0-setup.exe`.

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
