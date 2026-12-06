# TinyPlayer

[English](README.en.md) | [简体中文](README.md) | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | Español | [Deutsch](README.de.md) | [Français](README.fr.md)

Reproductor de vídeo local y biblioteca multimedia personal para Windows y macOS, hecho con Rust, egui (OpenGL) y libmpv. Busca ser rápido, estable y ligero.

Por ahora la interfaz solo está en chino simplificado e inglés.

## Funciones principales

- **Reproducción**: motor libmpv con decodificación por hardware, cambio de velocidad, avance fotograma a fotograma, bucle A-B, capítulos y marcadores, vista previa en la barra de progreso, reanudar donde lo dejaste, temporizador de apagado
- **Imagen y sonido**: relación de aspecto, recorte de bandas negras, rotar y voltear, color, mejora de calidad, mapeo de tonos HDR, interpolación de fotogramas; pista de audio, canales, retardo, ecualizador de 10 bandas, normalización de volumen, volumen recordado por dispositivo de salida
- **Subtítulos**: carga automática, subtítulos dobles, tamaño, posición, fuente, color y contorno, retardo
- **Ventana**: pantalla completa, reproducción sin bordes, imagen en imagen, siempre encima, recuerda la disposición de la ventana, varias ventanas
- **Multivista**: hasta 4 vídeos a la vez en una ventana, con una disposición que se divide libremente; se pueden enlazar o escuchar solo el seleccionado
- **Panorama VR**: vídeos de 180° / 360° en una pantalla normal
- **Biblioteca**: escaneo de carpetas y miniaturas, etiquetas, favoritos, colecciones, más reproducidos, búsqueda, cambio de nombre, mover entre discos, detección de posibles duplicados, contraseña de la biblioteca, papelera de reciclaje (borrar se puede deshacer; restaurar o vaciar con un clic)
- **Estadísticas de visualización**: cuánto ves cada día y a qué horas sueles ver; solo se guarda la duración y la hora, nunca qué viste
- **Otros**: instancia única, asociación de archivos (instalador de Windows), teclas multimedia del sistema, evita la suspensión durante la reproducción, actualizaciones dentro de la app, modo privado, tema oscuro/claro

## Descarga

Descárgalo desde [Releases](https://github.com/calabli/TinyPlayer/releases):

- Windows x64: `-setup.exe` (instalador, no necesita permisos de administrador) o `.zip` (portátil)
- macOS (Apple silicon): `.dmg`; ábrelo y arrastra TinyPlayer a Aplicaciones

Los paquetes no están firmados con un certificado de pago, así que Windows SmartScreen o macOS pueden bloquearlos la primera vez. En macOS, ábrelo una vez y luego haz clic en «Abrir igualmente» en Ajustes del Sistema → Privacidad y seguridad.

## Documentación

La documentación detallada solo está en chino simplificado:

| Documento | Contenido |
|---|---|
| [Documentación del producto](docs/product.md) | Qué es, todas las funciones y sus reglas, atajos de teclado, referencia de ajustes, rendimiento, privacidad, limitaciones conocidas, planes |
| [Documentación técnica](docs/architecture.md) | Arquitectura, mapa de módulos, canal de renderizado, multivista, almacenamiento, integración con el sistema, actualizaciones, compilación y publicación, solución de problemas, convenciones de desarrollo |
| [Registro de cambios](CHANGELOG.en.md) | Cambios de cada versión (en inglés) |
| [Licencias de terceros](THIRD_PARTY.en.md) | Licencias de libmpv y otros componentes (léelo antes de distribuir; en inglés) |

## Compilar y ejecutar

```bash
cargo run --release -- "D:/path/to/video.mp4"
```

El script de compilación copia libmpv desde `third_party/mpv/<platform>/` junto al ejecutable:

| Plataforma | Archivo necesario |
|---|---|
| Windows | `third_party/mpv/windows/libmpv-2.dll` (del paquete `mpv-dev-x86_64` de [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases)) |
| macOS | `third_party/mpv/macos/libmpv.2.dylib` (cópialo de Homebrew después de `brew install mpv` e incluye sus bibliotecas) |

libmpv es grande, así que no está en git.

## Empaquetado

| Plataforma | Comando | Resultado |
|---|---|---|
| Windows | `powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1` | `dist\TinyPlayer-<version>-windows-x64.zip` (portátil: descomprimir y usar, unos 48 MB). Con [Inno Setup](https://jrsoftware.org/isinfo.php) instalado, también un instalador `-setup.exe` que no necesita permisos de administrador |
| macOS | `scripts/package-macos.sh` (necesita `brew install mpv dylibbundler` y las herramientas de línea de comandos de Xcode) | `dist/TinyPlayer.app` y `dist/TinyPlayer-<version>-macos-<arch>.dmg` (unos 32 MB; ábrelo y arrastra TinyPlayer a Aplicaciones). Define `SIGN_IDENTITY` y `NOTARY_PROFILE` para firmar y notarizar |

La versión mínima de macOS en la que funciona el paquete depende de sus bibliotecas, y el script la escribe en `Info.plist`. Con el libmpv de Homebrew suele ser la versión del sistema de la máquina que lo compiló.

Por defecto, el script de macOS solo hace una firma ad hoc, que funciona sin problemas en tu propio Mac. A quien se lo envíes le aparecerá bloqueado la primera vez: tiene que abrirlo una vez y luego hacer clic en «Abrir igualmente» en Ajustes del Sistema → Privacidad y seguridad. Un paquete firmado con un Developer ID y notarizado no se bloquea. El paquete solo funciona en la arquitectura en la que se compiló. Al final, el script carga cada biblioteca del paquete y falla si alguna no carga o aún depende de Homebrew.

GitHub Actions compila los paquetes de Windows x64 y macOS (Apple silicon) al subir una etiqueta `v*` o al ejecutar el flujo de trabajo a mano; se pueden descargar desde la ejecución en la página de Actions. Una etiqueta también los publica en Releases, junto con el código fuente de las bibliotecas de terceros incluidas. Ningún paquete está firmado con un certificado de pago, así que Windows SmartScreen o macOS pueden bloquearlos la primera vez que se abren.

Antes de distribuir TinyPlayer, lee lo que dice [THIRD_PARTY.en.md](THIRD_PARTY.en.md) sobre la licencia de libmpv (GPL / LGPL).

## Licencia

Copyright (C) 2026 calabli

TinyPlayer se publica bajo la [Licencia Pública General de GNU, versión 3 o posterior](LICENSE) (GPL-3.0-or-later), sin ninguna garantía. Las licencias de terceros están en [THIRD_PARTY.en.md](THIRD_PARTY.en.md).
