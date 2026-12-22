# El celular como cámara, en la calle — plan de trabajo

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** que el teléfono llegue al PC también por datos móviles, sin configurar nada, y que desde él se maneje lo básico del directo.

**Architecture:** un servicio de encuentro en Cloudflare (Worker + Durable Object, aparte del de donaciones) sólo intercambia, cifradas, las direcciones de los dos equipos. Con ellas los dos abren un camino UDP directo; un puente a cada lado mete por ese camino el SRT de la etapa 1 (que sigue apuntando a 127.0.0.1) y un canal de mando cifrado. El vídeo nunca pasa por el servicio.

**Tech Stack:** Rust (`crates/phone`, `aes-gcm`, `tungstenite` con rustls, `igd-next`); Cloudflare Workers (JS, Durable Objects con hibernación, `wrangler` 4); Kotlin (RootEncoder 2.8.2 `SrtStream`, `javax.crypto`, `HttpURLConnection`, `ConnectivityManager`).

**Spec:** `docs/superpowers/specs/2026-12-20-celular-como-camara-design.md` (etapa 2). Partimos de la etapa 1 (`docs/superpowers/plans/2026-12-20-celular-en-casa.md`), ya hecha: receptor SRT, fuente, QR, `Finder` en UDP 4547, vídeo en UDP 4548, cortes, `SrtPace`. El servidor de respaldo es la etapa 3.

## Global Constraints

- Nada que instalar, ni router que tocar, ni direcciones que escribir: sólo el QR de la etapa 1.
- El servicio de encuentro **nunca** lleva vídeo ni sonido, no conoce la clave y no guarda nada cuando se van.
- Orden de caminos: red local → directo. Conectado, no se cambia de camino salvo que se corte.
- Retraso SRT: el de la etapa 1 en la red local; 2000 ms por el camino directo.
- Claves derivadas con `pairing::derive` (HMAC-SHA256), una por uso: `room`, `meet`, `path`, `control` (además de `video`, `other-app`, `find`).
- Lo que llega de la red se trata como dañino: tamaños con tope, firmas comprobadas, nada repetido vale dos veces.
- La clave y las derivadas nunca salen en registros, avisos, copias de seguridad ni en el registro del directo del teléfono.
- Textos del PC con `tr("es", "en")`; del teléfono en `values` y `values-es`. Comentarios en español.
- Pruebas sin micrófono, cámara ni perfil reales (`MIDULIVE_CONFIG_DIR`); en pruebas sólo se escucha en 127.0.0.1.
- Commits locales, sin coautoría, sin push. **Publicar el Worker, instalar y publicar las apps piden permiso al usuario.**
- Versiones: NEXARA LIVE 0.14.0; Android 0.3.0 (código 12).

## Review Focus

1. El teléfono pasa de wifi a datos (o al revés) con el directo en marcha: vuelve solo por el camino que haya, sin tocar nada (tarea 9).
2. El PC cambia de dirección pública o se reinicia mientras el teléfono está fuera: el teléfono se vuelve a encontrar con él por el servicio (tareas 5 y 9).
3. Un mensaje viejo o copiado (tarjeta, sondeo, orden) se repite: no vale (tareas 1, 4 y 6).
4. Tras «Desvincular», el teléfono antiguo ya no encuentra ni manda nada: la sala y las claves cambian (tareas 2 y 5).
5. El servicio de encuentro está caído o tarda: la red local sigue igual y el teléfono dice claro qué pasa (tareas 5 y 9).

## Archivos

| Archivo | Para qué |
|---|---|
| `encuentro/` (Worker, `wrangler.toml`, `prueba.mjs`) | el servicio de encuentro |
| `crates/phone/src/seal.rs` | cifrar y firmar mensajes cortos |
| `crates/phone/src/meet.rs` | sala, tarjeta y cliente del servicio |
| `crates/phone/src/candidates.rs` | direcciones propias: red local, IPv6, STUN, puerto del router |
| `crates/phone/src/path.rs` | abrir el camino directo |
| `crates/phone/src/bridge.rs` | puente del camino al receptor SRT y al mando |
| `crates/phone/src/remote.rs` | el mando: mensajes, repetidos, respuestas |
| `src/engine/phone.rs`, `src/control.rs`, `src/ui/phone_camera.rs` | unirlo al programa |
| Android `live/Seal.kt`, `Meet.kt`, `Stun.kt`, `Path.kt`, `Bridge.kt`, `Remote.kt`, `ConnectionTest.kt`; `ui/RemotePanel.kt` | lo mismo en el teléfono |

---

### Task 1: Sellar mensajes, igual en los dos lados

**Files:** Create `crates/phone/src/seal.rs`, Android `live/Seal.kt`; Modify `crates/phone/Cargo.toml` (`aes-gcm` 0.10), `lib.rs`; Test en el propio módulo y `LogicTest.kt`.

**Interfaces — Produces:** `seal(key: &str, purpose: &str, aad: &[u8], plain: &[u8]) -> Vec<u8>` y `open(key, purpose, aad, sealed: &[u8]) -> Option<Vec<u8>>`: AES-256-GCM con la clave `derive(key, purpose)` (64 hex → 32 bytes), salida `nonce(12) ‖ cifrado ‖ etiqueta(16)`, entrada de más de 4096 bytes → `None`. Kotlin: `Seal.seal(key, purpose, aad, plain): ByteArray`, `Seal.open(...): ByteArray?`.

- [ ] Pruebas: `opens_what_it_seals`; `another_purpose_or_aad_does_not_open`; `a_changed_byte_does_not_open`; `too_big_is_refused`; `same_vector_as_the_phone` (clave `"00"×32`, uso `meet`, aad `"sala"`, nonce fijo inyectado sólo en pruebas → mismos bytes en Rust y Kotlin).
- [ ] `cargo test -p nexara-phone seal` y `gradle :app:testDebugUnitTest` → FAIL; implementar; → PASS.
- [ ] Commit en cada repositorio `feat: sellar mensajes del celular`.

### Task 2: El servicio de encuentro

**Files:** Create `encuentro/worker.js`, `encuentro/wrangler.toml` (nombre `nexara-encuentro`, Durable Object `Sala` con SQLite sin usar su almacenamiento, `[[ratelimits]]`), `encuentro/package.json`, `encuentro/prueba.mjs`, `encuentro/LEEME.txt`.

**Interfaces — Produces:**
- Sala = `derive(key, "room")` (64 hex); otra cosa → 404.
- PC: `GET /v1/<sala>/pc` con `Upgrade: websocket`. Hibernación; `"ping"` → `"pong"` con respuesta automática (no despierta al objeto). Un PC por sala: el nuevo cierra al anterior.
- Teléfono: `POST /v1/<sala>/celular`, cuerpo = tarjeta sellada (≤ 2048 bytes). El objeto la pasa al PC como `{"id":n,"celular":"<base64>"}`, espera `{"id":n,"pc":"<base64>"}` 8 s y la devuelve con 200. Sin PC conectado → 404; no contesta → 504.
- Topes: 20 peticiones por minuto y dirección (binding de límites); 6 tarjetas por minuto y sala; cuerpo > 2048 → 413. Nada en disco: lo de cada sala vive en memoria y se va con ella.

- [ ] `prueba.mjs` con `wrangler dev` en 127.0.0.1 (como `donaciones/prueba.mjs`): `pasa_la_tarjeta_y_vuelve_la_del_pc`; `sin_pc_es_404`; `pc_mudo_es_504`; `el_segundo_pc_echa_al_primero`; `cuerpo_grande_413`; `muchas_tarjetas_429`; `otra_sala_no_se_entera`; `ping_pong_sin_despertar`.
- [ ] `npm test` → FAIL; implementar; → PASS.
- [ ] **Antes de publicar** (no en esta tarea): calcular con los precios vigentes de Cloudflare el uso de un PC esperando 24 h y de 100 conexiones al día, y anotarlo en `LEEME.txt` con la fuente. Si no cabe en el plan gratis, se para y se decide con el usuario.
- [ ] Commit `feat: servicio de encuentro`.

### Task 3: Las direcciones de cada equipo

**Files:** Create `crates/phone/src/candidates.rs`; Modify `Cargo.toml` (`igd-next`, síncrono).

**Interfaces — Produces:** `stun(socket: &UdpSocket, server: SocketAddr, wait: Duration) -> Option<SocketAddr>` (petición de enlace RFC 5389, respuesta con `XOR-MAPPED-ADDRESS` y el mismo id de transacción); `gather(v4: &UdpSocket, v6: Option<&UdpSocket>) -> Vec<SocketAddr>`: red local IPv4, IPv6 globales, la pública por STUN (`stun.cloudflare.com:3478`, si no `stun.l.google.com:19302`) y la del router; `RouterPort::open(port: u16) -> Option<RouterPort>` (UPnP, 2 h) con `public() -> SocketAddr`; al soltarla, el puerto se cierra.

- [ ] Pruebas con un servidor STUN falso en 127.0.0.1: `reads_the_mapped_address`; `ignores_an_answer_to_another_question`; `garbage_is_none`; `no_answer_in_time_is_none`; `gather_has_no_loopback_and_no_repeats`.
- [ ] FAIL; implementar; PASS. UPnP no se prueba en automático: sin router que conteste, `open` da `None` en menos de 3 s.
- [ ] Commit `feat: direcciones del PC`.

### Task 4: Abrir el camino y el puente

**Files:** Create `crates/phone/src/path.rs`, `crates/phone/src/bridge.rs`.

**Interfaces — Produces:**
- Datagramas del camino, primer byte: `0x50` sondeo, `0x51` respuesta, `0x00` SRT, `0x02` mando, `0x4B` sigo aquí, `0x54` prueba de conexión, `0x55` informe de la prueba.
- Sondeo = `0x50 ‖ sesión(8) ‖ contador(4) ‖ HMAC-SHA256(derive(key,"path"))[..16]`; respuesta igual con `0x51`. Contador repetido o menor → se ignora.
- `punch(sockets: &[Arc<UdpSocket>], key: &str, theirs: &[SocketAddr], until: Instant) -> Option<Chosen>`: sondea todas a la vez cada 100 ms; gana la primera respuesta válida, y entre las que lleguen en 200 ms más, la IPv6. `Chosen { socket, peer, rtt }`.
- `Bridge::start(chosen: Chosen, video: SocketAddr, control: SocketAddr) -> io::Result<Bridge>`: `0x00` → receptor SRT local y vuelta; `0x02` → mando local y vuelta; `0x4B` cada 2 s; 6 s sin nada → `Bridge::lost()` es verdad. Responde a `0x54` con `0x55` cada segundo (recibidos, perdidos, bytes).

- [ ] Pruebas, los dos lados en 127.0.0.1: `finds_the_one_that_answers` (entre 3 direcciones muertas y 1 viva); `a_wrong_key_never_wins`; `an_old_probe_is_ignored`; `srt_goes_through_the_bridge` (emisor SRT de prueba de la etapa 1 → puente → `Receiver`: llegan las unidades); `control_goes_through_and_back`; `silence_is_lost` (≤ 6,5 s); `test_traffic_is_counted`.
- [ ] FAIL; implementar con hilos, sin tokio; PASS. Commit `feat: camino directo y puente`.

### Task 5: El PC espera por internet

**Files:** Create `crates/phone/src/meet.rs`; Modify `src/engine/phone.rs` (`Status::Connected` lleva `Route { Local, Direct }`), `src/config.rs` (`PhoneCamera.mute_pc_outside: bool = true`), `Cargo.toml` (`tungstenite` con rustls).

**Interfaces — Consumes:** tareas 1–4. **Produces:** `room(key) -> String`; `Card { who: Who, at_ms: u64, session: [u8; 8], addrs: Vec<SocketAddr> }` en JSON `{"v":1,"quien":"pc"|"celular","t":…,"s":"<hex>","dir":["ip:puerto",…]}`, sellada con `meet` y aad = sala; vale si `at` está a menos de 60 s. `Meet::start(url: &str, key: &str, answer: Box<dyn FnMut(Card) -> Option<Card> + Send>) -> Meet`: conecta, `ping` cada 30 s, reconecta con espera 1, 2, 4… hasta 60 s. `MEET_URL` es una constante; en pruebas, `NEXARA_MEET_URL`.

- [ ] Pruebas: `a_card_goes_and_comes_back`; `an_old_or_foreign_card_is_refused`; `unpairing_changes_the_room`; `meet_reconnects_after_the_service_drops` (servicio WebSocket falso en 127.0.0.1); `the_pc_waits_only_while_the_phone_is_in_some_scene`; `pc_mic_is_muted_outside_and_restored` (sólo con `Route::Direct` y `mute_pc_outside`; al terminar vuelve como estaba).
- [ ] FAIL; implementar: al recibir una tarjeta, `gather` + `punch` 8 s; si hay camino, `Bridge` al receptor de la etapa 1. `RouterPort` del puerto de vídeo mientras espera. PASS.
- [ ] Commit `feat: el PC espera al celular por internet`.

### Task 6: El mando

**Files:** Create `crates/phone/src/remote.rs`; Modify `src/control.rs` (`Order::PhoneMute`, `Order::BeRightBack(bool)`, rutas `celular/silencio`, `ya-vuelvo/si`, `ya-vuelvo/no`), `src/engine/phone.rs` (mando en UDP 4549 en la red local y detrás del puente), `src/ui/show.rs`.

**Interfaces — Produces:** petición sellada con `control`: `{"s":"<sesión hex>","n":<contador>,"o":"<ruta de Order>"}`; respuesta sellada `{"n":…,"ok":bool,"por":"<motivo>"?,"estado":{"escenas":[…],"escena":"…","directo":bool,"microPc":bool,"celularMudo":bool,"yaVuelvo":bool}}`. Por sesión, un contador menor o igual al último no vale; se recuerdan 4 sesiones. `Remote::handle(&mut self, sealed: &[u8]) -> Option<(Order, Box<dyn FnOnce(Reply) -> Vec<u8>>)>`.

- [ ] Pruebas: `each_order_reaches_the_pc` (todas las rutas); `a_repeated_order_does_nothing`; `another_key_gets_no_answer`; `scene_from_the_phone_changes_what_is_on_air_also_in_studio_mode`; `starting_without_destinations_says_why`; `be_right_back_from_the_phone_cancels_the_end_by_absence`.
- [ ] FAIL; implementar con la cola de órdenes de `phone.rs` que ya existe; PASS. La página web de control no cambia ni se abre a internet.
- [ ] Commit `feat: mando desde el celular`.

### Task 7: Lo que ve el usuario en el PC

**Files:** Modify `src/ui/phone_camera.rs`, `src/ui/main_view.rs`, `crates/platform-windows/src/process.rs` (`keep_awake`); Test `src/ui/ui_tests/phone_camera.rs`.

- [ ] Estado en Fuentes: «Conectado · wifi», «Conectado · directo», «Sin señal», «Esperando al celular…».
- [ ] Propiedades: «En la calle, silenciar el micrófono del PC» (sí por defecto) y **«Voy a salir»**: mantiene el PC despierto y esperando hasta apagarlo a mano, y repasa con ✓/✗: «Celular emparejado», «Conexión probada desde la calle», «Destinos listos», «Servicio de encuentro alcanzable».
- [ ] «Usar otra app»: si el router abrió el puerto, enseña también la dirección pública y dice «Sirve también en la calle»; si no, «Sólo en el wifi de casa».
- [ ] Pruebas: `route_is_shown_in_sources`; `going_out_keeps_the_pc_awake_until_turned_off`; `going_out_checklist`; `other_app_says_where_it_works`. FAIL; implementar; PASS; capturas en español e inglés.
- [ ] Commit `feat: el PC para salir a la calle`.

### Task 8: El teléfono encuentra al PC por internet

**Files:** Android: Create `live/Meet.kt`, `live/Stun.kt`, `live/Path.kt`, `live/Bridge.kt`; Test `LogicTest.kt` y `MeetTest.kt`.

**Interfaces — Consumes:** formatos de las tareas 2, 4 y 5 (mismos bytes). **Produces:** `Meet.ask(url, pairing, card): Card?` (POST, 10 s); `Stun.mapped(socket, server): InetSocketAddress?`; `Path.punch(sockets, key, theirs, millis): Chosen?`; `Bridge.start(chosen, srtLocalPort, controlLocalPort): Bridge` con `lost`, `stop()`.

- [ ] Pruebas JVM con servidores falsos en 127.0.0.1: `card_matches_the_pc_bytes` (vector compartido con la tarea 5); `stun_reads_the_mapped_address`; `punch_finds_the_live_address`; `old_probe_is_ignored`; `bridge_carries_srt_and_control`; `meet_says_why` (404 → «Tu PC no está esperando», 504 → «Tu PC no contesta», sin red → «Sin conexión a internet»).
- [ ] FAIL; implementar; PASS. Commit `feat: encontrar el PC por internet`.

### Task 9: El teléfono se conecta solo, en casa o fuera

**Files:** Modify `live/Broadcast.kt`, `live/PcLink.kt`, `live/LiveService.kt`, `ui/MainScreen.kt`, `live/Journal.kt`.

- [ ] Al conectar: `PcLink.find` 2 s en la red local; si no, encuentro + camino directo; si no, «Esta red no deja llegar a tu PC» con el botón «Transmitir desde el teléfono».
- [ ] Por el camino directo el `SrtStream` apunta al puente en 127.0.0.1 con 2000 ms de retraso; el rótulo dice «Directo» o «Wifi de casa», junto a la calidad y los datos gastados en este directo.
- [ ] Si cambia la red o el puente dice `lost`, se repite la búsqueda sin preguntar, con las esperas de `Broadcast.retryDelay`.
- [ ] El registro del directo anota el camino y cada cambio, nunca la sala ni las direcciones completas.
- [ ] Pruebas: `tries_home_first`; `falls_back_to_direct`; `says_when_nothing_works`; `a_network_change_reconnects`; `direct_uses_two_seconds_of_margin`. FAIL; implementar; PASS.
- [ ] Commit `feat: el celular llega al PC desde la calle`.

### Task 10: El mando y «Probar conexión» en el teléfono

**Files:** Create `live/Remote.kt`, `live/ConnectionTest.kt`, `ui/RemotePanel.kt`; Modify `ui/MainScreen.kt`, `ui/SettingsSheet.kt`, `values*/strings.xml`, `app/build.gradle.kts` (0.3.0, código 12).

- [ ] Panel con: escenas, «Silenciar celular», «Silenciar PC» (separados), «Ya vuelvo», «Empezar directo» y «Terminar directo» con segundo toque. Si el PC dice que no puede empezar, se enseña su motivo.
- [ ] Al desconectar con el directo en marcha: «Terminar el directo», «Dejar «Ya vuelvo»» o «Seguir sin celular».
- [ ] «Probar conexión» (el diseño decía no apagar el wifi, pero su resultado del 20-dic manda medir sin él): pide apagar el wifi («Apaga el wifi para probar como en la calle»), espera a estar por datos, y envía `0x54` 10 s a 1,5, 3 y 5 Mbps. Resultado: la calidad más alta con menos del 1 % perdido (5 → 1080p, 3 → 720p, 1,5 → 480p) o «Desde la calle no llegará bien». Añade «Vale para esta red móvil y este lugar». Se propone tras emparejar y el PC lo marca en «Voy a salir».
- [ ] Pruebas: `orders_are_counted_and_sealed`; `start_needs_two_taps`; `test_result_picks_the_quality`; `leaving_live_asks_what_to_do`. FAIL; implementar; PASS; `gradle :app:testDebugUnitTest :app:assembleRelease`.
- [ ] Commit `feat: mando y prueba de conexión en el celular`.

### Task 11: Todo junto

- [ ] Suites completas de las dos apps y `npm test` del encuentro; `cargo check --tests` sin avisos nuevos.
- [ ] De punta a punta en este PC: `wrangler dev` + NEXARA con perfil de pruebas + teléfono virtual (con `NEXARA_MEET_URL` y la red local apagada para la app): imagen, sonido, mando, corte y vuelta por el camino directo.
- [ ] **Con permiso del usuario:** publicar el Worker en su Cloudflare (tras el cálculo de costos de la tarea 2), instalar el PC 0.14.0 y el teléfono 0.3.0.
- [ ] Con su teléfono: «Probar conexión» en casa con el wifi apagado; 30 min por datos en movimiento; apagar y encender los datos tres veces sin que caiga el directo; mando desde la calle.
- [ ] Texto para su página de privacidad (no se publica): el servicio de encuentro, el STUN y el router ven las direcciones de internet de los dos equipos mientras se conectan.
- [ ] Actualizar notas, la guía y la memoria del proyecto.
