// Lo que ve quien dona. Sin recursos de fuera: carga al instante y nadie más
// sabe quién la visita. El plano del fondo es el de la escena de inicio.
const escapar = (t) => String(t).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

const REDES = {
  twitch: { nombre: "Twitch", color: "#9146ff", url: "https://www.twitch.tv/" },
  youtube: { nombre: "YouTube", color: "#ff0033", url: "https://www.youtube.com/channel/" },
  kick: { nombre: "Kick", color: "#53fc18", url: "https://kick.com/" },
};

/** Texto oscuro o claro, lo que se lea mejor sobre `color`. */
function sobre(color) {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16));
  return r * 0.299 + g * 0.587 + b * 0.114 > 140 ? "#0a1016" : "#ffffff";
}

const estilo = (marca) => `
@font-face{font-family:Inter;font-weight:500;src:url(/fuente-500.woff2) format("woff2");font-display:swap}
@font-face{font-family:Montserrat;font-weight:700;src:url(/fuente-700.woff2) format("woff2");font-display:swap}
:root{color-scheme:dark;--fondo:#0b1219;--caja:#101a26;--linea:#22344a;--texto:#e8eef5;--suave:#9fb2c8;--marca:${marca};--sobre:${sobre(marca)}}
*{box-sizing:border-box}
body{margin:0;min-height:100dvh;background:var(--fondo);color:var(--texto);font:500 17px/1.5 Inter,"Segoe UI",sans-serif;overflow-x:hidden}
.plano{position:fixed;inset:0;width:100%;height:100%;z-index:-1;fill:none;stroke:var(--marca);opacity:.34;mask-image:linear-gradient(90deg,#0003 25%,#000 70%)}
main{width:100%;max-width:1120px;min-height:100dvh;margin:auto;padding:40px 20px;display:grid;grid-template-columns:minmax(0,1fr);gap:36px;align-content:center}
h1,button,.fila span,.alerta strong{font-family:Montserrat,"Segoe UI",sans-serif}
h1{font-size:clamp(40px,7vw,76px);line-height:1.02;letter-spacing:-.02em;margin:0;text-wrap:balance;overflow-wrap:anywhere}
p{margin:0;overflow-wrap:anywhere}
.texto{color:var(--suave);font-size:21px;margin-top:16px;max-width:32ch}
.canales{display:flex;flex-wrap:wrap;gap:10px 26px;margin:28px 0 0;padding:0;list-style:none}
.canales a{color:var(--suave);text-decoration:none;display:flex;gap:9px;align-items:center}
.canales a:hover{color:var(--texto)}
.canales b{color:var(--texto)}
.canales i{width:7px;height:20px}
${Object.entries(REDES).map(([id, r]) => `.canales .${id}{background:${r.color}}`).join("")}
form{background:var(--caja);border:1px solid var(--linea);padding:26px 24px;display:grid;gap:24px}
fieldset{border:0;padding:0;margin:0;min-width:0}
legend,.campo>span{display:block;padding:0;color:var(--suave);margin-bottom:8px}
.fila{display:grid;gap:8px;grid-template-columns:1fr 1fr}
.fila label{position:relative;cursor:pointer;display:grid}
.fila label:last-child:nth-child(odd){grid-column:1/-1}
.fila input{position:absolute;inset:0;width:100%;height:100%;opacity:0;margin:0;cursor:pointer}
.fila span{display:grid;align-content:center;padding:10px 13px;border:1px solid var(--linea);font-weight:700}
.fila small{font-weight:500}
.fila input:hover+span{border-color:var(--suave)}
.fila input:checked+span{border-color:var(--marca);box-shadow:inset 4px 0 0 var(--marca);background:color-mix(in srgb,var(--marca) 12%,transparent)}
#montos span{text-align:center;font-size:20px;font-variant-numeric:tabular-nums}
.fila input:focus-visible+span,button:focus-visible,a:focus-visible,.campo input:focus-visible,textarea:focus-visible{outline:2px solid var(--marca);outline-offset:2px}
.campo{display:block}
.campo input,textarea{width:100%;font:inherit;color:inherit;background:var(--fondo);border:1px solid var(--linea);border-radius:0;padding:10px 13px}
#otro{margin-top:8px}
::placeholder{color:var(--suave);opacity:1}
textarea{resize:vertical;min-height:78px;display:block}
button{font:inherit;font-weight:700;font-size:21px;padding:13px;border:0;background:var(--marca);color:var(--sobre);cursor:pointer}
button:hover{filter:brightness(1.1)}button:disabled{opacity:.6;cursor:wait}
#error{color:#ff9d94}#error:empty{display:none}
small{color:var(--suave);font-size:15px;line-height:1.35}
.alerta{margin-top:36px;max-width:420px}
.alerta>div{margin-top:8px;background:var(--caja);border-left:5px solid var(--marca);padding:14px 18px}
.alerta strong{display:block;font-size:27px;line-height:1.15;overflow-wrap:anywhere}
.alerta em{font-style:normal;color:var(--marca)}
.alerta p:last-child:not(:empty){margin-top:6px}
.volver{color:var(--marca);display:inline-block;margin-top:24px}
[hidden]{display:none!important}
.pie{display:flex;justify-content:center;align-items:center;gap:8px;padding:18px 20px 26px;color:var(--suave);font-size:14px}
.pie a{color:var(--texto);font-weight:500;text-decoration:none}.pie a:hover{text-decoration:underline}.pie svg{width:18px;height:17px}
@media(min-width:900px){main.dos{grid-template-columns:minmax(0,1fr) 440px;gap:72px;align-items:center}form{padding:30px 28px}}
@media(max-width:899px){.plano{opacity:.16}.alerta{margin-top:28px}}`;

const PLANO = `<svg class="plano" viewBox="0 0 1280 720" preserveAspectRatio="xMaxYMid slice" aria-hidden="true"><g transform="rotate(-9 640 360)">
<path stroke-width="5" d="M330 95H1400M330 95V800M330 520H520M700 95v190M700 360v155M590 520h230M820 520v110M1080 95v215M1080 380v250M900 520h500M820 700h600"/>
<path stroke-width="1.2" d="M410 160h130v80H410zM430 180h90v40h-90zM420 600h60v110h-60zM700 285a75 75 0 0 1 75 75M590 520a95 95 0 0 0-95-95M1080 310a72 72 0 0 0-72 72M820 630a75 75 0 0 0-75 75M1080 630a75 75 0 0 1 75 75M690 88h90M690 102h90M324 420v90M338 420v90"/>
<g stroke-width="2"><circle cx="770" cy="610" r="75"/><circle cx="770" cy="610" r="150" opacity=".6"/><circle cx="770" cy="610" r="228" opacity=".35"/></g></g></svg>`;

// Pie con el isotipo de NEXARA: cada página cuenta con qué se hizo.
const PIE = `<footer class="pie"><svg viewBox="0 0 542 512" aria-hidden="true"><defs><linearGradient id="nx" gradientUnits="userSpaceOnUse" x1="433" y1="0" x2="81" y2="512"><stop offset="0" stop-color="#4593E0"/><stop offset=".55" stop-color="#378ADD"/><stop offset="1" stop-color="#1D9E75"/></linearGradient></defs><path fill="url(#nx)" fill-rule="evenodd" d="M 118.89 203.26 L 118.89 352.04 L 164.75 306.18 L 164.75 249.12 Z M 423.55 162.33 L 377.85 208.02 L 377.85 265.25 L 423.55 310.94 Z M 13.71 14.82 L 13.71 497.97 L 194.04 497.97 L 194.04 386.55 L 241.87 338.72 L 300.77 338.72 L 459.07 497.01 L 528.21 497.01 L 528.21 13.71 L 347.26 13.71 L 347.26 129.21 L 299.45 177.01 L 243.31 177.01 L 81.12 14.82 Z M 71.70 89.20 L 197.28 214.78 L 197.28 300.14 L 135.42 362.00 L 135.42 439.98 L 71.70 439.98 Z M 406.27 72.35 L 470.73 72.35 L 470.73 425.26 L 345.01 299.55 L 345.01 213.63 L 406.27 152.37 Z"/><circle cx="270.9" cy="258.1" r="93.7" fill="url(#nx)"/><circle cx="270.9" cy="258.1" r="51.9" fill="#FF3B4E"/></svg><span>Hecho con <a href="https://nexara.lat/live" rel="noopener">NEXARA LIVE</a></span></footer>`;

const GUION = `
const f=document.querySelector("form"),boton=f.querySelector("button"),error=document.querySelector("#error"),otro=f.otro,ver=id=>document.getElementById(id);
const dinero=(n,m)=>new Intl.NumberFormat("es-AR",{style:"currency",currency:m,maximumFractionDigits:n%1?2:0}).format(n);
const medio=()=>DATOS[f.medio.value];
const monto=()=>otro.value?Number(otro.value.replace(",",".")):Number(f.monto.value);
function pintar(){const m=medio(),n=monto(),d=n>0?dinero(n,m.moneda):"";boton.textContent=d?"Donar "+d:"Donar";
ver("v-nombre").textContent=f.nombre.value.trim()||"Anónimo";ver("v-texto").textContent=ALERTA.replace("{detalle}",d);ver("v-mensaje").textContent=f.mensaje.value.trim()}
let moneda;
function montos(){const m=medio();if(m.moneda===moneda)return pintar();moneda=m.moneda;otro.value="";otro.placeholder="Otro monto en "+(moneda==="ARS"?"pesos":"dólares");
ver("montos").replaceChildren(...m.montos.map((n,i)=>{const l=document.createElement("label"),r=document.createElement("input"),s=document.createElement("span");
r.type="radio";r.name="monto";r.value=n;r.defaultChecked=i===Math.min(1,m.montos.length-1);s.textContent=dinero(n,moneda);l.append(r,s);return l}));pintar()}
f.addEventListener("change",e=>{if(e.target.name==="medio")montos();else{if(e.target.name==="monto")otro.value="";pintar()}});
f.addEventListener("input",e=>{if(e.target===otro)f.querySelectorAll("[name=monto]").forEach(r=>r.checked=!otro.value&&r.defaultChecked);pintar()});
f.addEventListener("submit",async e=>{e.preventDefault();error.textContent="";boton.disabled=true;boton.textContent="Abriendo el pago…";
try{const r=await fetch("/crear",{method:"POST",headers:{"content-type":"application/json"},body:JSON.stringify({medio:f.medio.value,monto:monto(),nombre:f.nombre.value,mensaje:f.mensaje.value})});
const d=await r.json();if(!r.ok)throw new Error(d.error);location.href=d.url}
catch(x){error.textContent=x instanceof TypeError||x instanceof SyntaxError?"No hay conexión. Prueba de nuevo.":x.message;boton.disabled=false;pintar()}});
addEventListener("pageshow",()=>{boton.disabled=false;montos()});montos();`;

function html(p, titulo, clase, cuerpo, guion = "") {
  const nonce = crypto.randomUUID();
  const documento = `<!doctype html><html lang="es"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${escapar(titulo)}</title><meta property="og:title" content="${escapar(titulo)}"><meta name="theme-color" content="#0b1219">
<style nonce="${nonce}">${estilo(p.color)}</style>${PLANO}<main class="${clase}">${cuerpo}</main>${PIE}${guion && `<script nonce="${nonce}">${guion}</script>`}</html>`;
  return new Response(documento, {
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store",
      "content-security-policy": `default-src 'none'; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}'; font-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'`,
      "x-content-type-options": "nosniff",
      // «origin»: la propia página tiene que poder decir de dónde viene.
      "referrer-policy": "strict-origin",
    },
  });
}

function canales(p) {
  const uno = ({ red, nombre, id }) => {
    const r = REDES[red];
    return `<li><a href="${r.url}${encodeURIComponent(id)}" rel="noopener"><i class="${red}"></i><b>${escapar(nombre)}</b> ${r.nombre}</a></li>`;
  };
  return p.canales.length ? `<ul class="canales">${p.canales.map(uno).join("")}</ul>` : "";
}

/** `medios`: los que se pueden usar, por id. */
export function pagina(p, medios) {
  const ids = Object.keys(medios);
  const cabeza = `<h1>${escapar(p.titulo)}</h1>${p.texto && `<p class="texto">${escapar(p.texto)}</p>`}`;
  if (!ids.length) return html(p, p.titulo, "", `<div>${cabeza}<p class="texto">Todavía no se puede donar. Vuelve en un rato.</p>${canales(p)}</div>`);
  const datos = Object.fromEntries(ids.map((id) => [id, { moneda: medios[id].moneda, montos: medios[id].moneda === "ARS" ? p.ars : p.usd }]));
  const grupo = (moneda, leyenda) => {
    const suyos = ids.filter((id) => medios[id].moneda === moneda);
    const opcion = (id) =>
      `<label><input type="radio" name="medio" value="${id}"${id === ids[0] ? " checked" : ""}><span>${medios[id].nombre}<small>${medios[id].nota}</small></span></label>`;
    return suyos.length ? `<fieldset><legend>${leyenda}</legend><div class="fila">${suyos.map(opcion).join("")}</div></fieldset>` : "";
  };
  // Dentro de un <script>, «</» cerraría la etiqueta.
  const js = (valor) => JSON.stringify(valor).replace(/</g, "\\u003c");
  return html(p, p.titulo, "dos", `<div>${cabeza}${canales(p)}
<div class="alerta"><small>Así saldrá en el directo</small><div><strong id="v-nombre"></strong><em id="v-texto"></em><p id="v-mensaje"></p></div></div></div>
<form>${grupo("ARS", "Desde Argentina, en pesos")}${grupo("USD", "Desde otro país, en dólares")}
<fieldset><legend>Cuánto</legend><div class="fila" id="montos"></div>
<div class="campo"><input id="otro" name="otro" inputmode="decimal" autocomplete="off" aria-label="Otro monto"></div></fieldset>
<label class="campo"><span>Tu nombre (opcional)</span><input name="nombre" maxlength="40" autocomplete="nickname"></label>
<label class="campo"><span>Mensaje (opcional)</span><textarea name="mensaje" maxlength="200"></textarea></label>
<p id="error" role="alert"></p><button>Donar</button>
<small>Tu nombre y tu mensaje salen en el directo y se pueden leer en voz alta. El pago se hace en la web de Mercado Pago o de PayPal: aquí no se guarda ningún dato de pago.</small>
</form>`, `const DATOS=${js(datos)},ALERTA=${js(p.alerta)};${GUION}`);
}

const FINALES = {
  pagado: ["¡Gracias!", "Tu donación está confirmada. En unos segundos sale en el directo."],
  paypal: ["Falta confirmar", "PayPal aún no confirma el pago. Recarga esta página en unos segundos. Si sigue igual, mira en tu cuenta si se llegó a cobrar antes de intentarlo otra vez."],
  mercadopago: ["Pago en camino", "Saldrá en el directo en cuanto Mercado Pago lo confirme. Si elegiste pagar en efectivo, es cuando lo pagues en la sucursal. No hace falta que lo repitas."],
};

export function final(p, estado) {
  const [titulo, texto] = FINALES[estado];
  return html(p, titulo, "", `<div><h1>${titulo}</h1><p class="texto">${texto}</p><a class="volver" href="/">Volver a la página</a>${canales(p)}</div>`);
}
