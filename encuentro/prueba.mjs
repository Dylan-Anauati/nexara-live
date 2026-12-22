// Prueba de punta a punta del servicio de encuentro, en este equipo.
// Usa el wrangler que ya está en ../donaciones.
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const PUERTO = 8798, WEB = `http://127.0.0.1:${PUERTO}`, WS = `ws://127.0.0.1:${PUERTO}`;
const aqui = new URL(".", import.meta.url).pathname.replace(/^\/(\w:)/, "$1");
const wrangler = spawn(process.execPath, [join(aqui, "../donaciones/node_modules/wrangler/bin/wrangler.js"), "dev", "--config", join(aqui, "wrangler.toml"), "--local", "--ip", "127.0.0.1", "--port", String(PUERTO),
  "--persist-to", mkdtempSync(join(tmpdir(), "encuentro-")), "--show-interactive-dev-session=false"],
  { stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, WRANGLER_SEND_METRICS: "false" } });
let registro = "";
for (const s of [wrangler.stdout, wrangler.stderr]) s.on("data", (d) => (registro += d));

const sala = (n) => n.toString(16).padStart(64, "0");
const tarjeta = (sala, cuerpo, ip = "1.1.1.1") =>
  fetch(`${WEB}/v1/${sala}/celular`, { method: "POST", body: cuerpo, headers: { "cf-connecting-ip": ip } });
/** Un PC esperando; `responde` decide qué contestar a cada tarjeta. */
const pc = (sala, responde = (b) => b) => new Promise((ok, mal) => {
  const ws = new WebSocket(`${WS}/v1/${sala}/pc`);
  ws.cerrado = new Promise((r) => ws.addEventListener("close", (e) => r(e.code)));
  ws.addEventListener("message", (e) => {
    if (e.data === "pong") return ws.pong?.();
    const { id, celular } = JSON.parse(e.data);
    const r = responde(Buffer.from(celular, "base64"));
    if (r) ws.send(JSON.stringify({ id, pc: Buffer.from(r).toString("base64") }));
  });
  ws.addEventListener("open", () => ok(ws));
  ws.addEventListener("error", mal);
});

try {
  for (let i = 0; ; i++) {
    if (await fetch(WEB).then(() => true, () => false)) break;
    assert(i < 120, "no arranca");
    await new Promise((r) => setTimeout(r, 500));
  }
  assert.equal((await fetch(`${WEB}/v1/nada/celular`, { method: "POST", body: "x" })).status, 404, "una sala que no es una sala");

  // pasa_la_tarjeta_y_vuelve_la_del_pc
  const a = await pc(sala(1), (b) => Buffer.concat([Buffer.from("PC:"), b]));
  const r1 = await tarjeta(sala(1), "hola");
  assert.equal(r1.status, 200);
  assert.equal(await r1.text(), "PC:hola");

  // otra_sala_no_se_entera
  assert.equal((await tarjeta(sala(2), "hola", "2.2.2.2")).status, 404);

  // sin_pc_es_404 y pc_mudo_es_504
  const mudo = await pc(sala(3), () => null);
  const t0 = Date.now();
  assert.equal((await tarjeta(sala(3), "hola", "3.3.3.3")).status, 504);
  assert(Date.now() - t0 >= 7500, "espera unos 8 s");
  mudo.close();
  await mudo.cerrado;
  await new Promise((r) => setTimeout(r, 300));
  assert.equal((await tarjeta(sala(3), "hola", "3.3.3.3")).status, 404);

  // el_segundo_pc_echa_al_primero
  const b = await pc(sala(1), () => Buffer.from("nuevo"));
  assert.equal(await a.cerrado, 4000);
  assert.equal(await (await tarjeta(sala(1), "x", "4.4.4.4")).text(), "nuevo");

  // ping_pong (respuesta automática, sin despertar a la sala)
  const pong = new Promise((r) => b.addEventListener("message", (e) => e.data === "pong" && r(true)));
  b.send("ping");
  assert(await pong);

  // cuerpo_grande_413
  assert.equal((await tarjeta(sala(1), "x".repeat(2049), "5.5.5.5")).status, 413);

  // sin_pc_no_gasta_el_limite: mientras el PC no está, las tarjetas no cuentan
  const vacias = [];
  for (let i = 0; i < 7; i++) vacias.push((await tarjeta(sala(7), "x", `8.8.8.${i}`)).status);
  assert.deepEqual(vacias, [404, 404, 404, 404, 404, 404, 404]);
  const septima = await pc(sala(7));
  assert.equal((await tarjeta(sala(7), "x", "8.8.9.1")).status, 200, "al volver el PC, el celular entra");
  septima.close();

  // muchas_tarjetas_429 (por sala: 6 por minuto)
  const quinta = await pc(sala(5));
  const estados = [];
  for (let i = 0; i < 7; i++) estados.push((await tarjeta(sala(5), "x", `6.6.6.${i}`)).status);
  assert.deepEqual(estados, [200, 200, 200, 200, 200, 200, 429]);
  quinta.close();

  // y por dirección: 20 por minuto
  const otra = await pc(sala(9));
  const porIp = [];
  for (let i = 0; i < 22; i++) porIp.push((await tarjeta(sala(9 + i), "x", "7.7.7.7")).status);
  assert.equal(porIp.at(-1), 429, `${porIp}`);
  otra.close();
  b.close();
  console.log("Todo bien");
} catch (e) {
  console.error(registro.slice(-3000));
  throw e;
} finally {
  if (process.platform === "win32") spawnSync("taskkill", ["/PID", String(wrangler.pid), "/T", "/F"]);
  else wrangler.kill();
}
