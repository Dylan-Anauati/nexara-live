# Ficha para la Microsoft Store (borrador)

**Nombre:** NEXARA LIVE
**Categoría:** Foto y vídeo
**Precio:** gratis
**Política de privacidad:** https://nexara.lat/live/privacidad
**Sitio web:** https://nexara.lat/live
**Soporte:** soporte@nexara.lat
**Icono de la ficha:** `resources/store/ficha-icono-300.png`

**Términos de licencia (campo obligatorio para nosotros):** GNU General Public License v3.0, https://github.com/Dylan-Anauati/nexara-live/blob/main/LICENSE
Si se deja vacío, Microsoft aplica su licencia estándar, que contradice la GPL.

## Descripción breve
Transmite a Twitch, YouTube, Kick y más a la vez, con una sola codificación.

## Descripción
La cámara virtual es opcional y necesita tener OBS Studio instalado. Las páginas web como fuente usan Microsoft Edge WebView2, incluido en Windows 11.

NEXARA LIVE transmite tu directo a varias plataformas al mismo tiempo. Codifica el vídeo una sola vez y lo reparte a cada destino, así que tu PC trabaja casi como si emitieras a uno solo. Cada destino suma su propio envío de datos, así que la subida de tu internet sí cuenta.

- Twitch, YouTube, Kick y cualquier servidor RTMP a la vez.
- Lienzo vertical con sus propias posiciones, para TikTok, Reels y Shorts.
- Clips y grabación en horizontal y en vertical.
- Chats de tus plataformas en un solo lugar, también en pantalla.
- Bot con comandos, puntos, sorteos y moderación.
- Escenas con pantalla, ventanas, cámara, imágenes, vídeos y páginas web.
- Alertas, cuentas regresivas y la canción que suena.

Gratis, sin anuncios y sin crear una cuenta en Nexara. Algunas plataformas piden requisitos propios para transmitir, como un mínimo de seguidores.

Software libre (GPL-3.0). Basado en Midulive de midudev: versión modificada, no oficial. Código fuente: https://github.com/Dylan-Anauati/nexara-live

Twitch, YouTube, Kick, TikTok e Instagram son marcas de sus dueños. NEXARA LIVE no está afiliada a ellos.

## Por qué pide «runFullTrust» (para la revisión de Microsoft, en inglés)
NEXARA LIVE is a live streaming and recording desktop app written as a native Win32 program. It needs full trust to capture the screen and windows, encode video with the GPU drivers (NVENC, AMF, Quick Sync), capture the audio of individual programs (WASAPI process loopback), register global shortcuts, and send frames to a virtual camera already installed by the user. It installs no drivers or services, does not require administrator rights and does not update itself.

## Notas para quien la revise (en inglés)
No account is needed to test: open the app, add a source with "+" in the Sources panel and press "Iniciar grabación" (Start recording). Streaming needs a stream key from any platform, or an RTMP server in Settings > Stream > Custom RTMP.

Tips: the app has no purchases. Streamers may optionally link their own donation page; viewers pay in their browser through Mercado Pago or PayPal, and nothing in the app is unlocked by paying.

## Capturas
En `resources/store/capturas`, en este orden. Hechas con la 0.4.2 y un perfil de demostración: nombres, chat y juego son inventados.

1. `1-principal.png`: Transmite a varias plataformas a la vez, en horizontal y en vertical.
2. `2-simple.png`: Modo simple: elige qué mostrar, adónde va y empieza.
3. `3-alertas.png`: Alertas de seguidores, suscripciones y donaciones a tu gusto.
4. `4-bot.png`: Bot con comandos, mensajes automáticos, puntos y filtro de spam.
5. `5-inicio.png`: Cuenta atrás y chat en pantalla mientras llega tu público.
