# El celular como cámara (NEXARA LIVE 0.8.0)

Estado: aprobado por el usuario el 20-dic-2026.

## Para qué

El streamer usa su teléfono como cámara de NEXARA LIVE, en casa y en la calle.
El teléfono envía el vídeo una sola vez a su PC; el PC pone escenas, alertas y
chat y lo reparte a todas sus plataformas. El público es un streamer sin
conocimientos técnicos: **emparejar es escanear un QR y nada más**.

Lo que dijo el usuario:
- Quiere poder usarlo también en la calle.
- No quiere complicar a los usuarios con programas como Tailscale.
- Acepta la conexión automática por QR y, sólo para él, su propio servidor como
  segunda opción.

## Objetivos

1. Añadir el celular en el PC, escanear, tocar «Conectar cámara». El directo se empieza aparte.
2. Lo mismo en el wifi de casa y con datos móviles, sin que el usuario elija.
3. Si se corta la señal, el directo no se cae: sale «Ya vuelvo» y vuelve solo.
4. Desde el teléfono, en la calle, se puede manejar lo básico del directo.
5. Un usuario avanzado puede poner su propio servidor de respaldo.

## Fuera de esta versión

- App propia para iPhone.
- Varias cámaras de teléfono a la vez (una; emparejar otra sustituye a la anterior).
- Sumar wifi y datos a la vez (SRTLA), 60 fps, HEVC, pantalla del teléfono.
- Nombres de los seguidores de Kick: es otro trabajo, con su propio diseño, después.
- YouTube y Kick directos desde el teléfono sin PC: se retrasan a la siguiente de Android.

## Lo que sería un fracaso aunque funcione

- Que haya que instalar otra app, tocar el router o escribir una dirección.
- Que el vídeo o el sonido pasen por un servicio de NEXARA. El de encuentro nunca lleva vídeo.
- Que el usuario salga a la calle creyendo que funciona y descubra allí que no.
- Que el servidor de respaldo de una persona atienda a otras, o afecte a lo que ya corre en él.

## Formas consideradas

| | A favor | En contra |
|---|---|---|
| Tailscale | Poco que programar | Cada usuario instala y configura dos apps. **Descartada por el usuario** |
| Abrir un puerto a mano | Sin servicios | Difícil para el público; no sirve sin dirección pública propia |
| Todo el vídeo por un servidor | Funciona en cualquier red | Costo mensual por cada usuario |
| **Directa y automática, con QR** (elegida) | Nada que configurar; el vídeo no cuesta | Algunas redes no lo permiten; más trabajo |

## Lo que ve el usuario

**PC.** «+» en Fuentes → «Celular»:

```
┌ Usa tu celular como cámara ───────────┐
│   [ QR ]   1. Abre NEXARA LIVE        │
│            2. Toca «Usar con mi PC»   │
│            3. Escanea este código     │
│  Esperando al celular…                │
│  ▸ Usar otra app (Moblin, IRL Pro)    │
│  [ Desvincular ]                      │
└───────────────────────────────────────┘
```

La fuente se mueve, recorta y gira como una cámara. Su estado se ve en Fuentes:
«Conectado · wifi», «Conectado · directo», «Conectado · tu servidor», «Sin señal».

En las propiedades de la fuente:
- **Si se corta la señal:** pantalla «Ya vuelvo» incluida (por defecto) o una escena propia.
- **Si no vuelve, terminar el directo a los:** nunca / 10 / 30 / 60 min. Por defecto, 30.
- **En la calle, silenciar el micrófono del PC:** sí por defecto.
- **«Voy a salir»:** mantiene el PC despierto y a la espera del celular hasta que se apague a mano, y
  repasa lo necesario: celular emparejado, conexión probada, destinos listos.
- **Sonido del celular:** volumen y silencio, también en el mezclador.

**Teléfono (Android).** En la pantalla actual se elige el modo: «Directo desde el
teléfono» (lo que ya hay) o «A través de mi PC». En el segundo:
- Estado de la conexión, calidad y datos gastados.
- «Conectar cámara» sólo envía al PC; nunca sale al aire por sí solo. Un rótulo fijo dice
  «EN DIRECTO» o «Sólo conectado».
- Botones: escenas, silenciar el celular, silenciar el PC (separados), «Ya vuelvo», empezar y
  terminar el directo. Empezar y terminar piden un segundo toque, como en la página actual. Si
  el directo no puede empezar, el teléfono dice el motivo.
- Al desconectar con el directo en marcha pregunta: terminar el directo, dejar «Ya vuelvo» o seguir sin celular.
- **«Probar conexión»**: mide unos 30 segundos por los datos móviles (la app pide esa red; no apaga el wifi) y dice en claro si
  desde la calle funcionará y con qué calidad. La app lo propone tras emparejar, en casa.
  El resultado vale para esa red móvil: en otro lugar puede cambiar, y se dice.
- Si no hay camino directo ni respaldo: «Esta red no deja llegar a tu PC», con botón
  para transmitir desde el teléfono.

**Otras apps.** Muestra la dirección SRT y la contraseña para Moblin o IRL Pro. Sirve en
el wifi de casa y, si el router abre el puerto solo, también en la calle; la ventana dice
cuál es el caso. Con ellas no hay mando ni servidor de respaldo.

## Cómo se comporta

- **Corte:** 3 s sin imagen, con el celular visible en la escena en emisión, muestran «Ya vuelvo» o
  la escena elegida. Vuelve tras 3 s seguidos de imagen, para no parpadear.
- **Cambio a mano durante el corte:** la app ya no mueve la escena, igual que en los raids.
  En modo estudio tampoco cambia sola.
- **Fin por ausencia:** sólo si el corte fue sin querer y la app sigue mostrando el «Ya vuelvo»
  que puso por ese corte. Desconectar a propósito, un cambio de escena a mano o una orden del
  teléfono lo cancelan. Nunca actúa si el celular no estaba al aire ni en modo estudio.
- **Escenas desde el teléfono:** cambian lo que está al aire, también en modo estudio.
- **Sonido:** suena sólo mientras la fuente está en la escena en emisión, sincronizado con
  su imagen. Si el celular no llega por la red
  local, el micrófono del PC se silencia y vuelve a como estaba al terminar; se avisa en los dos.
- **Retraso:** margen corto en la red local; unos 2 s por datos, para recuperar pérdidas.
- **Calidad:** las tres que ya tiene la app (hasta 1080p30 a 5 Mbps). Baja y sube sola, según las pérdidas
  y el retraso que mida SRT: el control actual mira la cola de RTMP y aquí no sirve.
- **Cambio de red** (wifi ↔ datos): reconecta sin tocar nada; puede verse «Ya vuelvo».
- **El PC no se suspende** mientras hay directo, el celular está conectado o está «Voy a salir».
  Sin eso, la ventana avisa de que el PC podría dormirse antes de que llegues a conectar.
- **Orden de caminos:** red local → directo → servidor de respaldo si está puesto. Una vez
  conectado, no se cambia de camino salvo que se corte.

## Cómo se construye

Decisiones mías; el usuario delega el cómo.

### Transporte
SRT con H.264 y AAC en MPEG-TS, cifrado con la clave emparejada. Lo hablan también Moblin e
IRL Pro, y la biblioteca de la app Android (RootEncoder 2.8) ya trae emisor SRT.

Como esa biblioteca abre su propio socket, los caminos «directo» y «respaldo» usan un
**puente UDP**: el emisor SRT apunta a 127.0.0.1, el puente lleva los paquetes por el
socket que logró conectar y, en el PC, otro puente los entrega al receptor local. El
receptor SRT es uno solo para todos los casos.

### PC (Rust)
- Módulo nuevo para emparejar, buscar camino, puente, receptor y separar MPEG-TS.
- Descodificar con Media Foundation, por hardware si lo hay. Hoy sólo se descodifican
  archivos (`media.rs`); falta hacerlo en vivo.
- `SourceKind::Phone` y `CaptureKey::Phone`; publica en el `FrameSlot` como la cámara,
  con su hora, y el sonido entra como un `AudioInput` más del `Mixer`.
- El mando reutiliza `control::Order` y la cola de `phone.rs`, por el canal cifrado. La
  página web de control sigue igual y **no** se abre a internet.
- La escena de corte sigue el patrón de los raids en `ui/show.rs`.
- La clave se guarda con `sealed.rs`; si Windows no puede cifrarla, no se guarda y hay que
  emparejar otra vez. No entra en registros, y se excluye en `without_accounts` y `keep_accounts`.

### Android (Kotlin)
- Escáner de QR sin servicios de Google. Clave en `Vault`.
- `Broadcast` admite RTMP (actual) o SRT. Los fallos del modo PC no tocan el otro modo.

### Servicio de encuentro
Worker de Cloudflare nuevo, **aparte** del de donaciones. Pone en contacto a los dos equipos
de una sala para que intercambien direcciones, y nada más. Las direcciones van cifradas con
la clave del QR, que el servicio no conoce; la sala se identifica con un resumen de esa clave.
No guarda nada cuando se van. Con límites por dirección y por sala. Antes de publicarlo se
comprueba que el uso previsto cabe en el plan gratis.

Para abrir camino, cada equipo reúne su dirección local, IPv6, la pública (por STUN) y el
puerto que el router abra solo (UPnP / NAT-PMP, se cierra al salir), y prueban todas a la vez.

### Servidor de respaldo
Programa mínimo en contenedor que pasa paquetes cifrados entre los dos equipos. Sin vídeo en
disco, sin poder leerlo. Vacío de fábrica, en Ajustes avanzados: dirección y clave. El
teléfono lo recibe del PC, por el canal cifrado, sin escribir nada. **Ninguna dirección va en
el código ni en la descarga**: NEXARA no ofrece uno.

- Sólo atiende a quien tenga la clave; no contesta a los demás.
- Topes: 64 MB de memoria, un cuarto de procesador, 10 Mbps y 80 GB al mes. Al 80 % avisa;
  al tope, deja de pasar vídeo y lo dice.
- Un solo puerto UDP, sin acceso a las redes ni datos de otros contenedores.
- El teléfono muestra «Por tu servidor», porque gasta tráfico de pago.

## Seguridad y privacidad

- Clave al azar de 256 bits en el QR. «Desvincular» crea otra y corta al instante.
- Se usan claves distintas, derivadas de ésa, para vídeo, mando, encuentro y Moblin.
- Las órdenes del teléfono van autenticadas y no valen repetidas.
- Lo que llega de la red se trata como dañino: tamaños con tope y pruebas con datos rotos.
- La ventana del QR avisa de no enseñarlo en directo y se oculta de las capturas.
- La página de privacidad debe contar que el servicio de encuentro ve las direcciones de
  internet de los dos equipos mientras se conectan; también las ven el servicio STUN y, si se
  usa, el servidor de respaldo.

## Orden de trabajo

0. **Ensayo desechable:** con el teléfono real del usuario y sus datos móviles, ver si se abre
   el camino directo y aguanta 3 Mbps durante 15 min con pérdidas sin recuperar por debajo
   del 1 %. Si falla, la etapa 1 sigue igual y se
  decide con el usuario qué hacer con la 2 y la 3. Vale para su operador, no para todos.
1. **En casa:** receptor, fuente, QR, escena de corte y Moblin por wifi.
2. **En la calle:** encuentro, camino directo, «Probar conexión» y mando.
3. **Respaldo:** el servidor propio. Antes de instalarlo se mide el del usuario.

Cada etapa se puede usar por sí sola. Un fallo de la 0.7.0 pasa por delante.

### Resultado del ensayo (20-dic-2026)
Teléfono y línea reales del usuario, dentro de casa, señal 2 de 4:
- Camino directo las tres veces, por IPv4 e IPv6, 18–20 ms, y sigue al apagar el wifi.
- Sin paquetes perdidos en las pruebas con control de velocidad.
- Con el wifi encendido el PC recibió 0,7 Mbps en una prueba y hasta 2,2 en otra; sin wifi, unos 2,7.
  La misma línea dio 7 Mbps de subida en un medidor normal.
- **El criterio de 3 Mbps durante 15 min no se cumplió ni se llegó a probar los 15 min.** El camino
  sirve; la velocidad hay que volver a medirla en la calle con la app de verdad.

Lo que cambia en el diseño:
- «Probar conexión» mide con el wifi apagado: con él encendido sale de menos.
- La calidad baja también de tamaño (720p → 480p) cuando no hay 1,5 Mbps estables.
- El control frena una vez por atasco y espera a que se vacíe la cola; frenar sin parar, como en el
  ensayo, desaprovecha la mitad de la red.
- El servidor de respaldo no da más velocidad: sólo sirve si no hay camino directo.

## Cómo sabremos que está bien

- Pruebas automáticas: MPEG-TS con datos rotos, pérdidas y desorden simulados, emparejar y
  desvincular, órdenes repetidas, corte y vuelta, cambio a mano, fin por ausencia, topes.
- Con el teléfono real: 30 min por wifi y 30 min por datos en movimiento; sonido e imagen con
  menos de 80 ms de desfase; apagar y encender los datos tres veces sin que caiga el directo.
- Con un juego abierto, la parte del PC no baja de forma apreciable los FPS.
- No se prueba contra sus cuentas reales sin que él lo pida.

## Necesita permiso del usuario en su momento

- Instalar la versión de prueba en su teléfono (hoy la app sólo se probó en uno virtual).
- Publicar el servicio de encuentro en su cuenta de Cloudflare.
- Entrar a su servidor, instalar el contenedor y abrir el puerto.
- Publicar cualquiera de las dos apps.

Windows Firewall y el antivirus pueden pedir permiso la primera vez que el PC espera al
celular: la ventana lo explica antes de que salga.

## Lo que se deja a quien lo construya

Biblioteca SRT (nativa o en Rust), formato exacto de los mensajes, biblioteca del QR, nombres
de módulos, y si el puente y el respaldo comparten protocolo.
