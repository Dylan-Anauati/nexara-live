// Prueba de punta a punta sin cuentas: la página corre en este equipo y otro
// servidor hace de Mercado Pago y de PayPal.
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const CLAVE = "clave-de-prueba";
const pagos = {}, ordenes = {};
let caido = false, cobros = 0;
const bancos = createServer(async (req, res) => {
  let texto = "";
  for await (const t of req) texto += t;
  const cuerpo = req.headers["content-type"]?.includes("json") && texto ? JSON.parse(texto) : {};
  const di = (datos, estado = 200) => { res.writeHead(estado, { "content-type": "application/json" }); res.end(JSON.stringify(datos)); };
  if (caido) return di({ error: "caido" }, 500);
  if (req.url === "/checkout/preferences") {
    assert.equal(req.headers.authorization, "Bearer TOKEN-MP");
    pagos[cuerpo.external_reference] = cuerpo;
    return di({ init_point: `https://mp.example/${cuerpo.external_reference}` });
  }
  if (req.url.startsWith("/v1/payments/")) {
    const pago = pagos[req.url.split("/").pop()];
    return pago ? di(pago) : di({ error: "not_found" }, 404);
  }
  if (req.url === "/v1/oauth2/token") return di({ access_token: "A" });
  if (req.url === "/v2/checkout/orders") {
    const id = `ORDEN${String(Object.keys(ordenes).length).padStart(5, "0")}`;
    ordenes[id] = { purchase_units: cuerpo.purchase_units, entrada: cuerpo.payment_source.paypal.experience_context.landing_page };
    return di({ id, links: [{ rel: "payer-action", href: `https://pp.example/${id}` }] });
  }
  const [, id, cobrar] = req.url.match(/orders\/(\w+)(\/capture)?/) ?? [];
  if (!ordenes[id]) return di({}, 404);
  if (cobrar) {
    if (ordenes[id].purchase_units[0].payments) return di({ name: "UNPROCESSABLE_ENTITY", details: [{ issue: "ORDER_ALREADY_CAPTURED" }] }, 422);
    cobros++;
    ordenes[id].purchase_units[0].payments = { captures: [{ status: "COMPLETED", amount: ordenes[id].purchase_units[0].amount }] };
  }
  di(ordenes[id]);
});
await new Promise((listo) => bancos.listen(0, "127.0.0.1", listo));
const banco = `http://127.0.0.1:${bancos.address().port}`;
const PUERTO = 8799, WEB = `http://127.0.0.1:${PUERTO}`;
const vars = { MP_TOKEN: "TOKEN-MP", PAYPAL_ID: "id", PAYPAL_SECRET: "secreto", CLAVE, MP_API: banco, PAYPAL_API: banco };
const wrangler = spawn(process.execPath, ["node_modules/wrangler/bin/wrangler.js", "dev", "--local", "--ip", "127.0.0.1", "--port", String(PUERTO),
  "--persist-to", mkdtempSync(join(tmpdir(), "donaciones-")), "--show-interactive-dev-session=false",
  ...Object.entries(vars).flatMap(([k, v]) => ["--var", `${k}:${v}`])], { stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, WRANGLER_SEND_METRICS: "false" } });
let registro = "";
for (const s of [wrangler.stdout, wrangler.stderr]) s.on("data", (d) => (registro += d));

const crear = (datos, cabeceras = {}) =>
  fetch(`${WEB}/crear`, { method: "POST", headers: { origin: WEB, "content-type": "application/json", ...cabeceras }, body: JSON.stringify(datos) });
const nexara = async (ruta, opciones = {}) =>
  (await fetch(WEB + ruta, { ...opciones, headers: { authorization: `Bearer ${CLAVE}` } })).json();
const aviso = (id) => fetch(`${WEB}/aviso/mercadopago`, { method: "POST", body: JSON.stringify({ type: "payment", data: { id } }) });

try {
  for (let i = 0; ; i++) {
    if (await fetch(WEB).then((r) => r.ok, () => false)) break;
    assert(i < 120, "no arranca");
    await new Promise((r) => setTimeout(r, 500));
  }
  assert.equal((await fetch(`${WEB}/api/nuevas`)).status, 401);
  assert.equal((await fetch(`${WEB}/api/nuevas`, { headers: { authorization: "Bearer otra" } })).status, 401);
  assert.deepEqual(await nexara("/api/nuevas"), { ultima: 0, donaciones: [], medios: ["mercadopago", "paypal"] });

  // Los textos que pone el dueño salen escapados, y los montos absurdos se ignoran.
  await nexara("/api/pagina", { method: "POST", body: JSON.stringify({ titulo: "<b>Hola</b>", texto: "x", ars: [500, -1, "a"], usd: [], color: "red;}", alerta: "</script>{detalle}", canales: [{ red: "kick", nombre: "<i>", id: "a/b" }, { red: "otra", id: "x" }] }) });
  const portada = await (await fetch(WEB)).text();
  assert(portada.includes("&#60;b&#62;Hola") && !portada.includes("<b>Hola") && portada.includes('"montos":[500]') && portada.includes('"montos":[3,5,10,25]'));
  assert(!portada.includes("red;}") && portada.split("</script>").length === 2 && portada.includes('href="https://kick.com/a%2Fb"') && portada.includes("&#60;i&#62;"));
  for (const f of portada.match(/\/fuente-\d+\.woff2/g)) assert.equal(Buffer.from(await (await fetch(WEB + f)).arrayBuffer()).toString("latin1", 0, 4), "wOF2");

  assert.equal((await crear({ medio: "mercadopago", monto: 1000 }, { origin: "https://otra.example" })).status, 403);
  for (const monto of [-5, 0, 99, 1e9, "x", null]) assert.equal((await crear({ medio: "mercadopago", monto })).status, 400, `${monto}`);

  // Mercado Pago: sólo cuenta cuando él dice que está aprobado, y una vez.
  const { url } = await (await crear({ medio: "mercadopago", monto: 1500, nombre: " Ana\n\u202e ", mensaje: "¡Vamos! 🎉" })).json();
  const ref = url.split("/").pop(), pago = pagos["77"] = { status: "pending", external_reference: ref, transaction_amount: 1500, currency_id: "ARS" };
  assert.equal(pagos[ref].items[0].unit_price, 1500);
  await aviso("77");
  assert.equal((await nexara("/api/nuevas?desde=0")).donaciones.length, 0, "pendiente no es cobrado");
  pago.status = "approved";
  caido = true;
  assert.equal((await aviso("77")).status, 503, "que lo repita");
  caido = false;
  await Promise.all([aviso("77"), aviso("77"), fetch(`${WEB}/gracias?medio=mercadopago&payment_id=77`)]);
  assert.deepEqual((await nexara("/api/nuevas?desde=0")).donaciones, [{ n: 1, medio: "mercadopago", nombre: "Ana", mensaje: "¡Vamos! 🎉", monto: 1500, moneda: "ARS" }]);

  // Cada forma de pagar abre lo suyo, y el efectivo cuenta cuando se acredita.
  const efectivo = (await (await crear({ medio: "efectivo", monto: 2000 })).json()).url.split("/").pop();
  assert.deepEqual(pagos[efectivo].payment_methods.excluded_payment_types.map((t) => t.id), ["credit_card", "debit_card", "prepaid_card"]);
  assert.equal((await crear({ medio: "efectivo", monto: 500 })).status, 400);
  assert.equal((await crear({ medio: "toString", monto: 500 })).status, 400);
  const exterior = (await (await crear({ medio: "tarjeta_exterior", monto: 5 })).json()).url.split("/").pop();
  assert.equal(ordenes[exterior].entrada, "GUEST_CHECKOUT");

  // PayPal: se cobra al volver; recargar no cobra dos veces.
  const orden = (await (await crear({ medio: "paypal", monto: 4.5 })).json()).url.split("/").pop();
  for (let i = 0; i < 2; i++) assert((await (await fetch(`${WEB}/gracias?medio=paypal&token=${orden}`)).text()).includes("¡Gracias"));
  assert.equal(cobros, 1);
  const { ultima, donaciones } = await nexara("/api/nuevas?desde=1");
  assert.deepEqual([ultima, donaciones.length, donaciones[0].monto, donaciones[0].moneda], [2, 1, 4.5, "USD"]);
  assert(!(await (await fetch(`${WEB}/gracias?medio=paypal&token=NOEXISTE99`)).text()).includes("¡Gracias"));

  // Muchos intentos seguidos desde el mismo sitio se frenan.
  const estados = [];
  for (let i = 0; i < 12; i++) estados.push((await crear({ medio: "paypal", monto: 5 })).status);
  assert.equal(estados.at(-1), 429);
  console.log("Todo bien");
  if (process.argv.includes("--abierta")) await nexara("/api/pagina", { method: "POST", body: JSON.stringify({ texto: "Gracias por ayudar a que el directo siga.", alerta: "Te levantó del suelo · {detalle}", color: "#6fb1dc",
    canales: [{ red: "twitch", nombre: "canal_demo", id: "canal_demo" }, { red: "youtube", nombre: "canaldemo", id: "UC0000000000000000000000" }, { red: "kick", nombre: "canaldemo", id: "canaldemo" }] }) });
  if (process.argv.includes("--abierta")) await new Promise(() => {});
} catch (e) {
  console.error(registro.slice(-3000));
  throw e;
} finally {
  if (process.platform === "win32") spawnSync("taskkill", ["/PID", String(wrangler.pid), "/T", "/F"]);
  else wrangler.kill();
  bancos.close();
}
