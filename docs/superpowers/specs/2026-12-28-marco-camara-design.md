# Marco de la cámara (0.16.0)

**Para qué:** ponerle a la cámara un marco propio personalizable o una imagen importada, unido a la fuente.

**Qué se hace**
- «Borde» pasa a ser «Marco»: Ninguno, Color, Degradado, Neón, Doble, Mi imagen.
- Dos colores, grosor, brillo (Neón) y animación (Degradado y Neón: los colores giran).
- Los marcos propios siguen la forma de la fuente (rectángulo, redondeada, círculo).
- Mi imagen: PNG o WebP con transparencia, encima de la fuente; tamaño y posición; puede sobresalir.
- Se mueve, escala y oculta con la fuente en los dos lienzos; entra en la copia de seguridad.
- En todas las fuentes que ya admiten borde. El borde guardado se conserva como «Color».

**Qué no se hace:** marcos importados animados (GIF o vídeo); marco que siga la silueta al quitar el fondo.

**Enfoques**
1. Marco dentro de `Effects`, dibujado por el compositor como capa de la fuente (**elegido**: va siempre unido a la cámara).
2. Fuente «Marco» aparte: queda suelta y hay que moverla a mano.
3. Plantillas PNG solamente: no se pueden personalizar ni siguen la forma.
