// Página de donaciones de NEXARA LIVE, en Cloudflare Workers. Cobra por Mercado
// Pago (ARS) y PayPal (USD) en la cuenta del dueño y guarda lo cobrado para que
// NEXARA lo anuncie. Lo que se anuncia sale siempre de lo que responde el medio
// de pago, nunca de lo que diga el navegador ni el aviso.
import { DurableObject } from "cloudflare:workers";
import { pagina, final } from "./pagina.js";
import fuente500 from "./fuentes/500.woff2";
import fuente700 from "./fuentes/700.woff2";

const ARS = { via: "mercadopago", moneda: "ARS", min: 100, max: 1_000_000 };
const USD = { via: "paypal", moneda: "USD", min: 1, max: 500 };
/** Formas de pagar. Todas acaban en la cuenta de Mercado Pago o de PayPal del dueño. */
const MEDIOS = {
  mercadopago: { ...ARS, nombre: "Mercado Pago", nota: "Con tu cuenta" },
  tarjeta: { ...ARS, nombre: "Tarjeta", nota: "Débito o crédito", sin: ["ticket"] },
  efectivo: { ...ARS, nombre: "Efectivo", nota: "Rapipago o Pago Fácil", min: 1000, sin: ["credit_card", "debit_card", "prepaid_card"] },
  paypal: { ...USD, nombre: "PayPal", nota: "Con tu cuenta" },
  tarjeta_exterior: { ...USD, nombre: "Tarjeta", nota: "Visa, Mastercard…", entrada: "GUEST_CHECKOUT" },
};
const PAGINA = {
  titulo: "Apoya el directo", texto: "", ars: [1000, 3000, 5000, 10000], usd: [3, 5, 10, 25],
  color: "#378ADD", alerta: "Donación · {detalle}", canales: [],
};
const POR_MINUTO = 10;
const DIA = 86_400_000;

/** Guarda las donaciones y los textos de la página. Sólo hay una. */
export class Caja extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.intentos = new Map();
    // `n`: orden en que se cobraron; vacío mientras no se ha pagado.
    this.sql.exec(`CREATE TABLE IF NOT EXISTS pagos (ref TEXT PRIMARY KEY, creado INTEGER NOT NULL, medio TEXT NOT NULL,
      nombre TEXT NOT NULL, mensaje TEXT NOT NULL, n INTEGER UNIQUE, monto REAL, moneda TEXT)`);
    this.sql.exec("CREATE TABLE IF NOT EXISTS ajustes (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL)");
  }

  pagina() {
    const [fila] = this.sql.exec("SELECT json FROM ajustes").toArray();
    return fila ? { ...PAGINA, ...JSON.parse(fila.json) } : PAGINA;
  }

  guardarPagina(ajustes) {
    this.sql.exec("INSERT OR REPLACE INTO ajustes VALUES (1, ?)", JSON.stringify(ajustes));
  }

  /** Anota un intento de pago. `false`: demasiados seguidos desde esa dirección. */
  abrir(ref, medio, nombre, mensaje, ip) {
    const ahora = Date.now();
    for (const [quien, veces] of this.intentos) {
      const vivas = veces.filter((t) => ahora - t < 60_000);
      vivas.length ? this.intentos.set(quien, vivas) : this.intentos.delete(quien);
    }
    const veces = this.intentos.get(ip) ?? [];
    if (veces.length >= POR_MINUTO) return false;
    this.intentos.set(ip, [...veces, ahora]);
    // Un pago en efectivo puede tardar días en acreditarse.
    this.sql.exec("DELETE FROM pagos WHERE n IS NULL AND creado < ?", ahora - 30 * DIA);
    this.sql.exec("INSERT INTO pagos (ref, creado, medio, nombre, mensaje) VALUES (?, ?, ?, ?, ?)", ref, ahora, medio, nombre, mensaje);
    return true;
  }

  /** Da por cobrado un intento, una sola vez aunque el aviso se repita. */
  cobrar(ref, medio, monto, moneda) {
    this.sql.exec(
      `UPDATE pagos SET n = (SELECT COALESCE(MAX(n), 0) + 1 FROM pagos), monto = ?, moneda = ? WHERE ref = ? AND medio = ? AND n IS NULL`,
      monto, moneda, ref, medio,
    );
  }

  /** Las cobradas después de la número `desde`; sin él, sólo por cuál va. */
  nuevas(desde) {
    const { ultima } = this.sql.exec("SELECT COALESCE(MAX(n), 0) AS ultima FROM pagos").one();
    const donaciones = desde === null ? []
      : this.sql.exec("SELECT n, medio, nombre, mensaje, monto, moneda FROM pagos WHERE n > ? ORDER BY n LIMIT 50", desde).toArray();
    return { ultima, donaciones };
  }
}

const json = (datos, status = 200) => Response.json(datos, { status, headers: { "cache-control": "no-store" } });
const fallo = (error, status) => json({ error }, status);

/** Una línea, sin caracteres de control ni invisibles, de `max` letras como mucho. */
function limpio(texto, max) {
  const linea = String(texto ?? "").replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, " ").replace(/\s+/g, " ").trim();
  return [...linea].slice(0, max).join("");
}

async function api(url, opciones, quien) {
  const r = await fetch(url, { ...opciones, signal: AbortSignal.timeout(15_000) });
  const datos = await r.json().catch(() => ({}));
  if (!r.ok) {
    // Sin el contenido: puede llevar datos de quien paga.
    console.error(`${quien}: ${r.status} ${datos.name ?? datos.error ?? ""}`);
    const error = new Error(quien);
    error.motivo = datos.details?.[0]?.issue;
    throw error;
  }
  return datos;
}

// ---- Mercado Pago

const mp = (env, ruta, cuerpo) =>
  api(`${env.MP_API ?? "https://api.mercadopago.com"}${ruta}`, {
    method: cuerpo ? "POST" : "GET",
    headers: { authorization: `Bearer ${env.MP_TOKEN}`, "content-type": "application/json" },
    body: cuerpo && JSON.stringify(cuerpo),
  }, "Mercado Pago");

async function crearMercadoPago(env, origen, ref, monto, titulo, medio) {
  const vuelta = `${origen}/gracias?medio=mercadopago`;
  const preferencia = await mp(env, "/checkout/preferences", {
    items: [{ title: titulo, quantity: 1, unit_price: monto, currency_id: "ARS" }],
    external_reference: ref,
    notification_url: `${origen}/aviso/mercadopago`,
    back_urls: { success: vuelta, pending: vuelta, failure: `${origen}/` },
    auto_return: "approved",
    ...(medio.sin && { payment_methods: { excluded_payment_types: medio.sin.map((id) => ({ id })) } }),
  });
  return preferencia.init_point;
}

/** Pregunta por un pago y, si está aprobado, lo cobra. */
async function mirarMercadoPago(env, caja, id) {
  if (!/^\d{1,20}$/.test(id ?? "") || !env.MP_TOKEN) return false;
  const pago = await mp(env, `/v1/payments/${id}`);
  if (pago.status !== "approved" || !pago.external_reference) return false;
  await caja.cobrar(pago.external_reference, "mercadopago", pago.transaction_amount, pago.currency_id);
  return true;
}

// ---- PayPal

async function paypal(env, ruta, cuerpo) {
  const base = env.PAYPAL_API ?? "https://api-m.paypal.com";
  const { access_token } = await api(`${base}/v1/oauth2/token`, {
    method: "POST",
    headers: { authorization: `Basic ${btoa(`${env.PAYPAL_ID}:${env.PAYPAL_SECRET}`)}`, "content-type": "application/x-www-form-urlencoded" },
    body: "grant_type=client_credentials",
  }, "PayPal");
  return api(base + ruta, {
    method: cuerpo ? "POST" : "GET",
    headers: { authorization: `Bearer ${access_token}`, "content-type": "application/json" },
    body: cuerpo && JSON.stringify(cuerpo),
  }, "PayPal");
}

async function crearPayPal(env, origen, ref, monto, titulo, medio) {
  const orden = await paypal(env, "/v2/checkout/orders", {
    intent: "CAPTURE",
    purchase_units: [{ custom_id: ref, description: titulo, amount: { currency_code: "USD", value: monto.toFixed(2) } }],
    payment_source: {
      paypal: {
        experience_context: {
          user_action: "PAY_NOW", shipping_preference: "NO_SHIPPING", landing_page: medio.entrada ?? "LOGIN",
          return_url: `${origen}/gracias?medio=paypal`, cancel_url: `${origen}/`,
        },
      },
    },
  });
  return orden.links.find((l) => l.rel === "payer-action" || l.rel === "approve").href;
}

/** Al volver de PayPal el pago está aceptado pero sin cobrar: se cobra aquí. */
async function cobrarPayPal(env, caja, id) {
  if (!/^[A-Z0-9]{8,30}$/.test(id ?? "") || !env.PAYPAL_ID) return false;
  try {
    await paypal(env, `/v2/checkout/orders/${id}/capture`, {});
  } catch (e) {
    if (e.motivo !== "ORDER_ALREADY_CAPTURED") throw e;
  }
  const orden = await paypal(env, `/v2/checkout/orders/${id}`);
  const unidad = orden.purchase_units?.[0];
  const cobro = unidad?.payments?.captures?.find((c) => c.status === "COMPLETED");
  if (!cobro) return false;
  await caja.cobrar(unidad.custom_id ?? cobro.custom_id, "paypal", Number(cobro.amount.value), cobro.amount.currency_code);
  return true;
}

// ---- Rutas

const cuentas = (env) => [env.MP_TOKEN && "mercadopago", env.PAYPAL_ID && env.PAYPAL_SECRET && "paypal"].filter(Boolean);
const medios = (env) => Object.fromEntries(Object.entries(MEDIOS).filter(([, m]) => cuentas(env).includes(m.via)));

async function crear(request, env, caja, origen) {
  // Sólo desde la propia página.
  if (request.headers.get("origin") !== origen) return fallo("Petición no válida", 403);
  const datos = await request.json().catch(() => null);
  const validos = medios(env);
  if (!Object.hasOwn(validos, datos?.medio)) return fallo("Elige cómo pagar", 400);
  const medio = validos[datos.medio];
  const { via, min, max, moneda } = medio;
  const monto = Math.round(Number(datos.monto) * 100) / 100;
  if (!(monto >= min && monto <= max)) return fallo(`El monto va de ${min.toLocaleString("es-AR")} a ${max.toLocaleString("es-AR")} ${moneda}`, 400);
  const ref = crypto.randomUUID();
  const ip = request.headers.get("cf-connecting-ip") ?? "";
  if (!(await caja.abrir(ref, via, limpio(datos.nombre, 40), limpio(datos.mensaje, 200), ip))) {
    return fallo("Demasiados intentos. Espera un minuto.", 429);
  }
  const { titulo } = await caja.pagina();
  try {
    return json({ url: await (via === "paypal" ? crearPayPal : crearMercadoPago)(env, origen, ref, monto, titulo, medio) });
  } catch {
    return fallo("El medio de pago no responde. Prueba de nuevo o elige el otro.", 502);
  }
}

async function iguales(a, b) {
  const huella = (t) => crypto.subtle.digest("SHA-256", new TextEncoder().encode(t));
  const [x, y] = (await Promise.all([huella(a), huella(b)])).map((h) => new Uint8Array(h));
  return x.reduce((dif, byte, i) => dif | (byte ^ y[i]), 0) === 0;
}

async function nexara(request, env, caja, url) {
  const clave = request.headers.get("authorization")?.replace(/^Bearer /, "") ?? "";
  if (!env.CLAVE || !(await iguales(clave, env.CLAVE))) return fallo("Clave incorrecta", 401);
  if (url.pathname === "/api/nuevas" && request.method === "GET") {
    const desde = url.searchParams.get("desde");
    return json({ ...(await caja.nuevas(/^\d{1,15}$/.test(desde ?? "") ? Number(desde) : null)), medios: cuentas(env) });
  }
  if (url.pathname === "/api/pagina" && request.method === "POST") {
    const d = await request.json().catch(() => ({}));
    const montos = (lista, { min, max }, otros) => {
      const buenos = (Array.isArray(lista) ? lista : []).map(Number).filter((n) => n >= min && n <= max).slice(0, 6);
      return buenos.length ? buenos : otros;
    };
    await caja.guardarPagina({
      titulo: limpio(d.titulo, 60) || PAGINA.titulo,
      texto: limpio(d.texto, 300),
      ars: montos(d.ars, ARS, PAGINA.ars),
      usd: montos(d.usd, USD, PAGINA.usd),
      color: /^#[0-9a-f]{6}$/i.test(d.color) ? d.color : PAGINA.color,
      alerta: limpio(d.alerta, 80) || PAGINA.alerta,
      canales: (Array.isArray(d.canales) ? d.canales : [])
        .filter((c) => ["twitch", "youtube", "kick"].includes(c?.red) && c.id)
        .slice(0, 3)
        .map((c) => ({ red: c.red, nombre: limpio(c.nombre, 40), id: limpio(c.id, 60) })),
    });
    return json({ ok: true });
  }
  return fallo("No existe", 404);
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const caja = env.CAJA.get(env.CAJA.idFromName("caja"));
    const ruta = `${request.method} ${url.pathname}`;
    if (ruta === "GET /") return pagina(await caja.pagina(), medios(env));
    const fuente = { "GET /fuente-500.woff2": fuente500, "GET /fuente-700.woff2": fuente700 }[ruta];
    if (fuente) return new Response(fuente, { headers: { "content-type": "font/woff2", "cache-control": "public, max-age=31536000, immutable" } });
    if (ruta === "POST /crear") return crear(request, env, caja, url.origin);
    if (ruta === "GET /gracias") {
      const paypal = url.searchParams.get("medio") === "paypal";
      const pagado = await (paypal
        ? cobrarPayPal(env, caja, url.searchParams.get("token"))
        : mirarMercadoPago(env, caja, url.searchParams.get("payment_id"))
      ).catch(() => false);
      return final(await caja.pagina(), pagado ? "pagado" : paypal ? "paypal" : "mercadopago");
    }
    if (ruta === "POST /aviso/mercadopago") {
      const cuerpo = await request.json().catch(() => ({}));
      const tipo = cuerpo.type ?? url.searchParams.get("type") ?? url.searchParams.get("topic");
      const id = cuerpo.data?.id ?? url.searchParams.get("data.id") ?? url.searchParams.get("id");
      // Si algo falla se contesta con error: Mercado Pago lo repite más tarde.
      if (tipo === "payment") {
        try {
          await mirarMercadoPago(env, caja, String(id ?? ""));
        } catch {
          return fallo("Reintentar", 503);
        }
      }
      return json({ ok: true });
    }
    if (url.pathname.startsWith("/api/")) return nexara(request, env, caja, url);
    return new Response("No existe", { status: 404 });
  },
};
