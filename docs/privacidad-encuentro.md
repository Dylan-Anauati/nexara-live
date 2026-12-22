# Texto para la página de privacidad (sin publicar)

Para revisar y añadir a la página de privacidad de nexara.lat. No se ha publicado.

## Celular como cámara desde la calle

Cuando el teléfono no encuentra al PC en la red de casa, los dos se ponen en contacto a través del **servicio de encuentro de NEXARA** (encuentro.nexara.lat, alojado en Cloudflare):

- El servicio sólo **presenta** a los dos equipos: el PC y el teléfono se pasan sus direcciones de internet en un mensaje **cifrado con la clave del código QR**, que el servicio no conoce y no puede leer.
- El servicio **no recibe vídeo ni sonido**: van directamente de un equipo al otro, cifrados.
- Mientras se conectan, el servicio, Cloudflare y los servidores STUN públicos que usan los equipos para saber su dirección de internet **ven las direcciones de internet** del PC y del teléfono. No se guardan en disco: la sala desaparece cuando el PC deja de esperar.
- Para que el PC pueda recibir desde la calle, puede pedirle a tu router que abra un puerto (UPnP), como ya hace con el vídeo.
- Cloudflare puede guardar registros técnicos de las conexiones (dirección de internet, fecha y hora) según su propia política de privacidad.
- Si no usas el celular fuera de casa, el PC sigue conectándose al servicio para esperar al teléfono mientras la fuente «Celular» está en una escena; puedes evitarlo desactivando «En la calle» en las propiedades de la fuente.
