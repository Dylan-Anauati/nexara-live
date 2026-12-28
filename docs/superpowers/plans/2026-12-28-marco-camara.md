# Plan: marco de la cámara (0.16.0)

**Diseño:** ../specs/2026-12-28-marco-camara-design.md. Se ejecuta en esta misma sesión.

1. **Datos** (`src/config.rs`): `FrameStyle { Solid, Gradient, Neon, Double, Image }` y en `Effects`: `frame`, `frame_rgb2`, `frame_glow`, `frame_animated`, `frame_path`, `frame_scale`, `frame_x`, `frame_y` (fracciones de la caja). Sin marco = `Solid` con grosor 0. Prueba: una configuración 0.15 conserva su borde; valores rotos se corrigen.
2. **Dibujo** (`crates/platform-windows/src/d3d.rs`, `compose_gpu.rs`, `compositor.rs`): `Ring` con `at()` en CPU y lo mismo en el shader; `Content::Ring`. Pruebas: GPU y CPU coinciden; cada estilo pinta su borde y deja el centro; la imagen se dibuja encima, escala y se mueve; sólo lo animado pide recomponer.
3. **Editor** (`src/ui/dialogs.rs`): fila «Marco» y sus campos. Prueba: elegir estilo pone grosor y conserva el resto.
4. Versión, paquete y revisión visual.

**A vigilar:** archivo de marco borrado; imagen sin centro transparente (avisar); círculo; cámara más pequeña que el marco; fuente oculta.
