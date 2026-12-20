# El celular como cámara, en casa — plan de trabajo

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** ver y oír el teléfono como una fuente más de NEXARA LIVE por el wifi de casa, emparejado con un QR, con «Ya vuelvo» cuando se corta.

**Architecture:** el teléfono envía H.264 + AAC en MPEG-TS por SRT cifrado; el PC lo recibe, lo separa, lo descodifica y lo publica en un `FrameSlot` y un `AudioInput`, como las demás capturas. La lógica de cortes es una máquina de estados pura, aparte de la ventana.

**Tech Stack:** Rust (`srt-protocol` 0.5, Media Foundation, GPUI); Kotlin (RootEncoder 2.8.2 `SrtStream`, ZXing core).

**Spec:** `docs/superpowers/specs/2026-12-20-celular-como-camara-design.md` (etapa 1). Encuentro, camino directo por datos, mando, «Voy a salir» y respaldo son etapas 2 y 3, con su propio plan.

## Global Constraints

- Emparejar es escanear un QR: nada de direcciones ni otra app.
- Corte: 3 s sin imagen; vuelta: 3 s seguidos de imagen. Fin por ausencia: nunca / 10 / 30 / 60 min, por defecto 30.
- Un solo teléfono; emparejar otro sustituye al anterior.
- Hasta 1080p30 a 5 Mbps. Sin HEVC.
- La clave (256 bits) nunca sale en registros, avisos ni copias de seguridad.
- Textos con `tr("es", "en")`; comentarios en español, salvo los crates `platform*`, en inglés.
- Pruebas sin micrófono, cámara ni perfil reales (`MIDULIVE_CONFIG_DIR`); en pruebas sólo se escucha en 127.0.0.1.
- No usar `cargo --workspace`. Commits locales, sin coautoría, sin push. Nada se publica.

## Review Focus

1. Datos dañados o ajenos en el puerto: se descartan, sin cierre ni crecer en memoria (tareas 1 y 2).
2. El PC cambia de dirección tras emparejar: el teléfono lo vuelve a encontrar (tareas 5 y 8).
3. Girar el teléfono o cambiar de calidad a mitad: la imagen cambia de tamaño sin cerrar la fuente (tarea 3).
4. Reloj del teléfono distinto o reiniciado al reconectar: imagen y sonido siguen juntos (tarea 4).
5. La fuente está en la escena pero nadie ha emparejado: no hay corte, ni «Ya vuelvo», ni fin del directo (tarea 7).

## Archivos

| Archivo | Para qué |
|---|---|
| `src/phone_camera/ts.rs` | separar MPEG-TS |
| `src/phone_camera/receiver.rs` | recibir SRT |
| `src/phone_camera/pairing.rs` | clave, QR, derivadas y búsqueda en la red |
| `src/phone_camera/playout.rs` | poner en hora y entregar |
| `src/phone_camera/cut.rs` | cortes, vuelta y fin por ausencia |
| `crates/platform-windows/src/decode.rs` | descodificar H.264 y AAC en vivo |
| `src/ui/phone_camera.rs` | ventana del QR y opciones de la fuente |
| Android `live/PcLink.kt`, `ui/Scan.kt` | enlace con el PC y escáner |

---

### Task 1: Separar MPEG-TS

**Files:** Create `src/phone_camera/mod.rs`, `src/phone_camera/ts.rs` (con sus pruebas); Modify `src/main.rs`.

**Interfaces — Produces:** `pub enum Unit { Video { pts: u64, data: Vec<u8> }, Audio { pts: u64, data: Vec<u8> } }` (pts en 90 kHz, ya sin la vuelta a cero de 33 bits; vídeo Annex B; audio con ADTS); `Demuxer::new()`, `Demuxer::push(&mut self, data: &[u8]) -> Vec<Unit>`.

- [ ] Pruebas, con un generador de TS en el propio módulo: `joins_a_frame_split_in_packets`; `keeps_audio_and_video_apart`; `pts_goes_on_after_the_33_bit_wrap`; `drops_a_frame_with_a_gap` (falta un paquete → no sale ese fotograma, sí el siguiente); `survives_garbage` (100 000 bytes al azar, troceados: no hay pánico y lo retenido no pasa de 4 MB).
- [ ] `cargo test phone_camera::ts` → FAIL; implementar; → PASS.
- [ ] Commit `feat: separar MPEG-TS`.

### Task 2: Recibir SRT

**Files:** Create `src/phone_camera/receiver.rs`; Modify `Cargo.toml`.

**Interfaces — Consumes:** `Demuxer`, `Unit`. **Produces:** `Receiver::start(port: u16, passphrase: String, latency: Duration, sink: Box<dyn FnMut(Event) + Send>) -> io::Result<Receiver>`; `enum Event { Connected(SocketAddr), Unit(Unit), Lost }`; soltar `Receiver` libera el puerto.

- [ ] Pruebas con un emisor en el mismo proceso: `receives_what_was_sent`; `recovers_losses` (5 % de pérdida y desorden, margen 400 ms → llega todo); `rejects_a_wrong_passphrase`; `a_new_connection_replaces_the_old`; `reports_lost_after_silence` (≤ 2 s); `ignores_strangers` (paquetes al azar: sin `Connected`); `frees_the_port`.
- [ ] FAIL; implementar sobre `srt-protocol` (versión exacta fijada) con hilo propio, sin tokio; PASS.
- [ ] **Comprobación que decide:** desde el teléfono virtual, una app mínima con RootEncoder `SrtStream` cifrado envía 60 s y el receptor saca vídeo y sonido. Si la biblioteca no se entiende con RootEncoder, se cambia por `libsrt` compilada como `crates/whisper`, con la misma interfaz.
- [ ] Commit `feat: recibir SRT`.

### Task 3: Descodificar en vivo

**Files:** Create `crates/platform-windows/src/decode.rs`; Modify su `lib.rs`.

**Interfaces — Produces:** `VideoDecoder::new(gpu: Option<Arc<Gpu>>) -> Result<Self, Error>`, `decode(&mut self, data: &[u8], pts: u64) -> Result<Vec<(u64, PixelBuffer)>, Error>`, `hardware(&self) -> bool`; `AudioDecoder::new()`, `decode(&mut self, adts: &[u8], pts: u64) -> Result<Vec<(u64, u32, Vec<f32>)>, Error>` (pts, frecuencia, estéreo intercalado).

- [ ] Pruebas con el codificador que ya existe: `decodes_what_we_encode` (30 fotogramas de color, mismo orden y color ±6); `follows_a_size_change` (1280×720 → 720×1280); `waits_for_a_keyframe`; `bad_data_is_an_error_not_a_crash`; `decodes_aac_tone` (440 Hz).
- [ ] FAIL; implementar con las MFT de H.264 y AAC en modo de baja latencia, por hardware y, si no, por CPU; `cargo test -p midulive-platform-windows decode` → PASS.
- [ ] Commit `feat: descodificar H.264 y AAC en vivo`.

### Task 4: La fuente «Celular»

**Files:** Create `src/phone_camera/playout.rs`; Modify `src/config.rs` (`SourceKind::Phone`), `src/engine/capture.rs` (`CaptureKey::Phone`), `src/engine/mod.rs:56`, `src/engine/core.rs`, y los `match` de `SourceKind` que pida el compilador.

**Interfaces — Consumes:** tareas 1–3. **Produces:** `Clock::new(margin: Duration)`, `Clock::at(&mut self, pts: u64, now: Instant) -> Instant`; `PhoneCapture::start(link: LinkSettings, slot: Arc<FrameSlot>, audio: Arc<AudioInput>, active: Arc<AtomicBool>)`, con `LinkSettings { port: u16, passphrase: String }`; `phone_camera::status() -> Status { Waiting, Connected { since: Instant }, Lost { since: Instant } }`.

- [ ] Pruebas: `image_and_sound_share_the_clock` (mismo pts → mismo instante); `a_restarted_phone_clock_starts_over` (salto > 2 s); `drift_is_corrected_without_jumps` (200 ppm durante 30 min simulados: desfase < 40 ms, ningún paso > 5 ms); `the_phone_source_is_saved_and_read`; `sound_only_on_air` (fuera de la escena en emisión no aporta muestras).
- [ ] FAIL; implementar; PASS. El receptor vive mientras exista la fuente en alguna escena, aunque no se vea: cambiar de escena no desconecta.
- [ ] Commit `feat: fuente Celular`.

### Task 5: Emparejar

**Files:** Create `src/phone_camera/pairing.rs`; Modify `src/config.rs` (`PhoneCamera { key, end_after: u32 = 30, cut_scene: Option<u64>, volume, muted }`), `src/backup.rs` (`without_accounts`, `keep_accounts`).

**Interfaces — Produces:** `new_key() -> Option<String>` (64 hex); `derive(key: &str, purpose: &str) -> String` (HMAC-SHA256; usos `video`, `other-app`, `find`); `qr_text(key: &str, address: Ipv4Addr, port: u16) -> String` = `nexaralive://celular#1.<clave>.<ip>.<puerto>`; `Finder::start(key) -> Finder`: responde en UDP 4547 a quien demuestre la clave y da el puerto. Vídeo en UDP 4548.

- [ ] Pruebas: `each_use_has_its_own_key`; `backup_never_has_the_key` (guardar y restaurar); `finder_answers_only_with_the_key`; `a_repeated_question_is_not_answered` (número al azar ya visto); `without_windows_encryption_nothing_is_saved`.
- [ ] FAIL; implementar; PASS. Commit `feat: emparejar el celular`.

### Task 6: La ventana

**Files:** Create `src/ui/phone_camera.rs`; Modify `src/ui/phone.rs` (`qr` pasa a `pub(super)`), `src/ui/dialogs.rs` (`NewSource::Phone` y propiedades), `src/ui/main_view.rs` (estado en Fuentes, mezclador); Test `src/ui/ui_tests/phone_camera.rs`.

- [ ] Pruebas: `adding_the_phone_shows_the_code`; `unpairing_cuts_and_changes_the_code`; `the_other_app_details_are_hidden_until_asked`; `phone_volume_is_in_the_mixer`; `only_one_phone_source_per_scene`.
- [ ] Copia exacta: «Usa tu celular como cámara», «1. Abre NEXARA LIVE en el celular», «2. Toca «Usar con mi PC»», «3. Escanea este código», «Esperando al celular…», «Usar otra app (Moblin, IRL Pro)», «Desvincular», «No enseñes este código en el directo.» y «Windows o tu antivirus pueden pedir permiso: acéptalo.»
- [ ] La ventana del QR se oculta de las capturas mientras esté abierta, aunque la opción general esté apagada.
- [ ] FAIL; implementar; PASS; captura en español e inglés. Commit `feat: ventana del celular`.

### Task 7: Cortes

**Files:** Create `src/phone_camera/cut.rs`; Modify `src/ui/show.rs`, `src/ui/main_view.rs`, `crates/platform-windows/src/process.rs` (`keep_awake(on: bool)`).

**Interfaces — Produces:** `Cut::step(&mut self, now: Instant, seen: Seen) -> Option<Action>`; `Seen { streaming, on_air, studio, connected_once, image: bool, left_on_purpose, scene: u64 }`; `Action { Hide { scene: Option<u64> }, Return { scene: u64 }, EndStream }`.

- [ ] Pruebas con reloj simulado: corte a los 3 s y no a los 2,9; vuelta tras 3 s seguidos, y una imagen suelta no basta; cambio a mano → no vuelve ni termina; modo estudio → nada; nunca conectado → nada; desconexión a propósito → nada; 30 min → `EndStream` una vez; con «nunca» → jamás; sin estar al aire → no termina.
- [ ] Sin escena elegida, la propia fuente muestra la imagen «Ya vuelvo» incluida en su recuadro.
- [ ] El PC no se suspende con directo en marcha ni con el celular conectado; al terminar vuelve a lo normal.
- [ ] FAIL; implementar; PASS. Commit `feat: «Ya vuelvo» cuando se corta el celular`.

### Task 8: La app Android

**Files:** en `nexara-live-android`: Create `live/PcLink.kt`, `ui/Scan.kt`; Modify `live/Broadcast.kt`, `Settings.kt`, `ui/MainScreen.kt`, `ui/MainActivity.kt`, `app/build.gradle.kts` (0.2.0, código 2); Test `LogicTest.kt`.

**Interfaces:** `parsePairing(text: String): Pairing?` con `Pairing(key, host, port)`; `Target.Pc`; `Broadcast.connect(pairing: Pairing)`.

- [ ] Antes de nada, primer commit local de la 0.1.0 tal como está (hoy no tiene ninguno); comprobar que no entran firma ni claves.
- [ ] Pruebas: `reads_the_pairing_code`; `rejects_other_codes`; `derives_the_same_key_as_the_pc` (vector compartido con la tarea 5); `srt_pace_brakes_once_per_jam`; `srt_pace_goes_back_up`; `drops_to_480p_below_1500`.
- [ ] «Usar con mi PC» → escáner → «Conectar cámara». Rótulo fijo «EN DIRECTO» o «Sólo conectado». La clave, en `Vault`.
- [ ] Si la dirección guardada no contesta en 2 s, buscar el PC en la red con la clave.
- [ ] El modo actual (Twitch o servidor propio) sigue igual: sus pruebas no cambian.
- [ ] `gradle :app:testDebugUnitTest :app:assembleRelease` → PASS. Commit.

### Task 9: Todo junto

- [ ] Suites completas de las dos apps; `cargo check --tests` sin avisos nuevos.
- [ ] Teléfono virtual → NEXARA con perfil de pruebas → servidor RTMP simulado: imagen, sonido, corte y vuelta.
- [ ] Copia de seguridad de la config del usuario, paquete 0.8.0 de prueba e instalación **con la app cerrada y su visto bueno**.
- [ ] Con su teléfono: 30 min por wifi (extensor incluido), desfase < 80 ms con una palmada, apagar y encender el wifi tres veces, Moblin o IRL Pro si tiene, y FPS de un juego con y sin la fuente.
- [ ] Actualizar notas, privacidad (sin publicar) y la memoria del proyecto.
