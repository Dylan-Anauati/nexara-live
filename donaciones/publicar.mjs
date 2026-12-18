// Publica la página de donaciones en tu cuenta de Cloudflare y deja en el
// portapapeles el código que se pega en NEXARA. Las claves de cobro van directas
// a Cloudflare: no se escriben en ningún archivo ni se ven en pantalla.
import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline/promises";

process.chdir(import.meta.dirname);
const salir = (texto) => { console.error(`\n${texto}`); process.exit(1); };
const WRANGLER = "node_modules/wrangler/bin/wrangler.js";
const wrangler = (args, opciones = {}) =>
  spawnSync(process.execPath, [WRANGLER, ...args], { encoding: "utf8", env: { ...process.env, WRANGLER_SEND_METRICS: "false" }, ...opciones });

async function preguntar(texto) {
  const r = createInterface({ input: process.stdin, output: process.stdout });
  const respuesta = await r.question(texto);
  r.close();
  return respuesta.trim();
}

/** Como una contraseña: no se ve lo que se pega. */
function secreto(texto) {
  return new Promise((listo) => {
    const { stdin, stdout } = process;
    let valor = "";
    stdout.write(texto);
    stdin.setRawMode(true);
    stdin.setEncoding("utf8");
    stdin.resume();
    const leer = (tecla) => {
      for (const c of tecla) {
        if (c === "\u0003") process.exit(1);
        if (c === "\r" || c === "\n") {
          stdin.off("data", leer);
          stdin.setRawMode(false);
          stdin.pause();
          stdout.write(valor ? " recibido\n" : " vacío\n");
          return listo(valor.trim());
        }
        valor = c === "\b" || c === "\u007f" ? valor.slice(0, -1) : c >= " " ? valor + c : valor;
      }
    };
    stdin.on("data", leer);
  });
}

async function mercadoPago() {
  console.log(`
MERCADO PAGO
  1. Entra en https://www.mercadopago.com.ar/developers/panel/app con tu cuenta.
  2. Crea una aplicación de pagos online con Checkout Pro.
  3. En «Credenciales de producción», copia el «Access Token» (empieza por APP_USR-).`);
  for (;;) {
    const MP_TOKEN = await secreto("Pégalo aquí y pulsa Enter (Enter solo: sin Mercado Pago): ");
    if (!MP_TOKEN) return {};
    const r = await fetch("https://api.mercadopago.com/users/me", { headers: { authorization: `Bearer ${MP_TOKEN}` } }).catch(() => null);
    if (r?.ok) {
      console.log(`  Correcto: cobrará la cuenta «${(await r.json()).nickname}».`);
      return { MP_TOKEN };
    }
    console.log(r ? "  Mercado Pago no lo acepta. Revisa que sea el Access Token de producción." : "  No hay conexión con Mercado Pago.");
  }
}

async function paypal() {
  console.log(`
PAYPAL
  1. Entra en https://developer.paypal.com/dashboard/applications/live con una cuenta Business.
  2. Crea una aplicación («Create App») en modo Live.
  3. Copia su «Client ID» y su «Secret».`);
  for (;;) {
    const PAYPAL_ID = await secreto("Client ID (Enter solo: sin PayPal): ");
    if (!PAYPAL_ID) return {};
    const PAYPAL_SECRET = await secreto("Secret: ");
    const r = await fetch("https://api-m.paypal.com/v1/oauth2/token", {
      method: "POST",
      headers: { authorization: `Basic ${Buffer.from(`${PAYPAL_ID}:${PAYPAL_SECRET}`).toString("base64")}`, "content-type": "application/x-www-form-urlencoded" },
      body: "grant_type=client_credentials",
    }).catch(() => null);
    if (r?.ok) {
      console.log("  Correcto.");
      return { PAYPAL_ID, PAYPAL_SECRET };
    }
    console.log(r ? "  PayPal no los acepta. Revisa que sean los de Live, no los de Sandbox." : "  No hay conexión con PayPal.");
  }
}

if (!process.stdin.isTTY) salir("Ábrelo con doble clic en publicar.cmd.");
if (!existsSync(WRANGLER)) {
  console.log("Preparando la herramienta de Cloudflare (sólo la primera vez)…");
  if (spawnSync("npm ci --no-fund --no-audit", { shell: true, stdio: "inherit" }).status) salir("No se pudo instalar.");
}
// `whoami` acaba bien aunque no haya sesión: se mira lo que dice.
const sesion = () => {
  const r = wrangler(["whoami"]);
  return r.status === 0 && !/not authenticated/i.test(r.stdout + r.stderr);
};
if (!sesion()) {
  console.log("Se abre Cloudflare en el navegador: entra o crea una cuenta gratis, y acepta.");
  wrangler(["login"], { stdio: "inherit" });
  if (!sesion()) salir("No se inició sesión en Cloudflare.");
}

const claves = { ...(await mercadoPago()), ...(await paypal()) };
const nombre = (await preguntar("\nNombre para la dirección, sin espacios [donaciones]: ")).toLowerCase() || "donaciones";
if (!/^[a-z0-9]([a-z0-9-]{0,50}[a-z0-9])?$/.test(nombre)) salir("Sólo letras, números y guiones.");

console.log(`
Publicando…
(Si tu cuenta es nueva, Cloudflare pregunta en inglés si quieres registrar un
subdominio workers.dev: responde «y», escribe el nombre que quieras, por ejemplo
el de tu canal, y confirma con «y». Será parte de la dirección pública.)
`);
// Con la salida a la vista: si no, Cloudflare no puede preguntar por el subdominio
// de una cuenta nueva. La dirección se lee del registro que deja en un archivo.
const registro = join(tmpdir(), `nexara-donaciones-${process.pid}.ndjson`);
const r = wrangler(["deploy", "--name", nombre], { stdio: "inherit", env: { ...process.env, WRANGLER_SEND_METRICS: "false", WRANGLER_OUTPUT_FILE_PATH: registro } });
const direccion = existsSync(registro) ? readFileSync(registro, "utf8").match(/https:\/\/[a-z0-9.-]+\.workers\.dev/)?.[0] : undefined;
rmSync(registro, { force: true });
if (r.status || !direccion) salir("No se pudo publicar.");
// Una clave nueva cada vez: si se filtró el código anterior, deja de valer.
claves.CLAVE = randomBytes(24).toString("hex");
const s = wrangler(["secret", "bulk", "--name", nombre], { input: JSON.stringify(claves), stdio: ["pipe", "pipe", "pipe"] });
if (s.status) salir(`${s.stderr}\nLa página está publicada, pero no se pudieron guardar las claves.`);

const copiado = spawnSync("clip", { input: `${direccion}#${claves.CLAVE}` }).status === 0;
console.log(`
Listo. Tu página: ${direccion}
(Una dirección nueva puede tardar un par de minutos en abrir.)

${copiado ? "El código de conexión está en el portapapeles." : "No se pudo copiar el código: vuelve a ejecutar esto."}
En NEXARA: Ajustes → Emisión → Donaciones, pégalo con Ctrl+V.
No lo enseñes en el directo.`);
