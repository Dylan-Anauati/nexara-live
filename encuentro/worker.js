// Servicio de encuentro de NEXARA LIVE, en Cloudflare Workers.
// Presenta al celular y al PC de una sala para que se pasen sus direcciones.
// - La sala es un resumen de la clave del QR: el servicio no conoce la clave.
// - Las tarjetas van cifradas con esa clave: el servicio no puede leerlas.
// - Nunca lleva vídeo ni sonido, y no guarda nada en disco: todo vive en memoria.
// El PC espera con un WebSocket que hiberna (no gasta mientras nadie llama);
// el celular hace un POST con su tarjeta y recibe la del PC.
import { DurableObject } from "cloudflare:workers";

const RUTA = /^\/v1\/([0-9a-f]{64})\/(pc|celular)$/;
const MAX = 2048;
const ESPERA = 8_000;
const POR_SALA = 6;
const MINUTO = 60_000;

const respuesta = (estado, texto = "") => new Response(texto, { status: estado });

export class Sala extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    // El PC dice «ping» cada 30 s: se contesta sin despertar a la sala.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    this.esperando = new Map();
    this.siguiente = 1;
    this.tarjetas = [];
  }

  async fetch(request) {
    const quien = new URL(request.url).pathname.split("/")[3];
    if (quien === "pc") {
      if (request.headers.get("upgrade") !== "websocket") return respuesta(426);
      // Un PC por sala: el nuevo echa al anterior.
      for (const viejo of this.ctx.getWebSockets()) viejo.close(4000, "otro PC");
      const [cliente, servidor] = Object.values(new WebSocketPair());
      this.ctx.acceptWebSocket(servidor);
      // Para elegir siempre el más reciente, aunque el viejo tarde en irse.
      servidor.serializeAttachment({ desde: Date.now() });
      return new Response(null, { status: 101, webSocket: cliente });
    }
    if (request.method !== "POST") return respuesta(405);
    if (Number(request.headers.get("content-length") ?? 0) > MAX) return respuesta(413);
    const cuerpo = new Uint8Array(await request.arrayBuffer());
    if (cuerpo.length > MAX) return respuesta(413);
    // El PC más reciente: uno viejo medio muerto puede seguir en la lista un rato.
    const pc = this.ctx
      .getWebSockets()
      .filter((ws) => ws.readyState === 1)
      .sort((a, b) => (b.deserializeAttachment()?.desde ?? 0) - (a.deserializeAttachment()?.desde ?? 0))[0];
    if (!pc) return respuesta(404, "el PC no está esperando");
    // Sólo cuentan las tarjetas con el PC presente: al volver, el celular entra enseguida.
    const ahora = Date.now();
    this.tarjetas = this.tarjetas.filter((t) => ahora - t < MINUTO);
    if (this.tarjetas.length >= POR_SALA) return respuesta(429);
    this.tarjetas.push(ahora);
    const id = this.siguiente++;
    const vuelta = new Promise((listo) => {
      this.esperando.set(id, listo);
      setTimeout(() => listo(null), ESPERA);
    });
    try {
      pc.send(JSON.stringify({ id, celular: btoa(String.fromCharCode(...cuerpo)) }));
    } catch {
      this.esperando.delete(id);
      return respuesta(404, "el PC no está esperando");
    }
    const suya = await vuelta;
    this.esperando.delete(id);
    return suya ? new Response(suya, { headers: { "content-type": "application/octet-stream" } }) : respuesta(504, "el PC no contesta");
  }

  async webSocketMessage(ws, mensaje) {
    if (typeof mensaje !== "string" || mensaje.length > MAX * 2) return;
    let datos;
    try {
      datos = JSON.parse(mensaje);
    } catch {
      return;
    }
    const listo = this.esperando.get(datos?.id);
    if (!listo || typeof datos.pc !== "string") return;
    let bytes;
    try {
      bytes = Uint8Array.from(atob(datos.pc), (c) => c.charCodeAt(0));
    } catch {
      return;
    }
    if (bytes.length <= MAX) listo(bytes);
  }

  async webSocketClose(ws, codigo) {
    try {
      ws.close(codigo === 1005 ? 1000 : codigo, "adiós");
    } catch {}
  }
}

export default {
  async fetch(request, env) {
    const ruta = new URL(request.url).pathname.match(RUTA);
    if (!ruta) return respuesta(404);
    const ip = request.headers.get("cf-connecting-ip") ?? "sin-ip";
    const { success } = await env.LIMITE.limit({ key: ip });
    if (!success) return respuesta(429);
    return env.SALA.get(env.SALA.idFromName(ruta[1])).fetch(request);
  },
};
