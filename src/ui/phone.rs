//! Ajustes → Directo → Control desde el celular: encenderlo y su código QR.

use super::main_view::{MainView, on};
use super::settings::{footnote, group, row};
use crate::i18n::tr;
use crate::phone;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// El código QR de `text`, en negro sobre blanco: así lo lee cualquier cámara.
pub(super) fn qr(text: &str, side: f32) -> Option<impl IntoElement + use<>> {
    let code = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let picture = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            // Con el borde blanco que pide la norma: cuatro módulos.
            let count = code.size() + 8;
            let step = bounds.size.width / count as f32;
            for y in 0..code.size() {
                let mut x = 0;
                while x < code.size() {
                    // Los módulos seguidos, de una vez: sin rayas entre ellos.
                    let run = (x..code.size()).take_while(|x| code.get_module(*x, y)).count() as i32;
                    if run > 0 {
                        let at = bounds.origin + point(step * (x + 4) as f32, step * (y + 4) as f32);
                        window.paint_quad(fill(Bounds::new(at, size(step * run as f32, step * 1.05)), black()));
                    }
                    x += run.max(1);
                }
            }
        },
    )
    .size_full();
    Some(div().flex_none().size(px(side)).rounded(px(8.)).bg(white()).overflow_hidden().child(picture))
}

pub fn settings_group(main: &Entity<MainView>, m: &MainView, cx: &App) -> Div {
    let settings = &m.config.phone;
    let mut rows = vec![row(
        tr("Manejar NEXARA LIVE desde el celular", "Control NEXARA LIVE from your phone"),
        Some(tr(
            "Escenas, micrófono, clips, marcas y sonidos en una página. No hay que instalar nada.",
            "Scenes, mic, clips, marks and sounds on a page. Nothing to install.",
        )),
        Switch::new("phone-enabled").checked(settings.enabled).on_change(on(main, |m, on: &bool, _, cx| m.set_phone(*on, cx))),
        cx,
    )];
    if settings.enabled && m.phone_error.is_none() {
        let link = phone::address().map(|ip| phone::link(ip, settings.port, &settings.key));
        let shown = match link.as_ref().and_then(|link| qr(link, 190.)) {
            Some(code) => {
                let copied = link.clone().unwrap_or_default();
                let steps = [
                    tr("1. Conecta el celular a la misma red wifi que este PC.", "1. Connect the phone to the same Wi-Fi as this PC."),
                    tr("2. Apunta con la cámara a este código y abre el enlace.", "2. Point the camera at this code and open the link."),
                    tr("3. En el menú del navegador, elige «Agregar a la pantalla de inicio».", "3. In the browser menu, choose “Add to Home Screen”."),
                ];
                h_flex()
                    .px_4()
                    .py_4()
                    .gap_6()
                    .items_start()
                    .child(code)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .text_sm()
                            .children(steps)
                            .child(
                                h_flex()
                                    .pt_2()
                                    .gap_2()
                                    .child(Button::new("phone-copy").outline().small().label(tr("Copiar enlace", "Copy link")).on_click(
                                        move |_, window, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                                            let note = tr("Enlace copiado", "Link copied");
                                            window.push_notification(gpui_kit::component::notification::Notification::info(note), cx);
                                        },
                                    ))
                                    .child(
                                        Button::new("phone-renew")
                                            .ghost()
                                            .small()
                                            .label(tr("Cambiar el código", "Change the code"))
                                            .tooltip(tr("Los celulares que ya lo usaban dejan de entrar", "Phones that were using it can no longer get in"))
                                            .on_click(on(main, |m, _: &ClickEvent, _, cx| m.renew_phone(cx))),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            None => div()
                .px_4()
                .py_3()
                .child(footnote(
                    tr("Este PC no está conectado a ninguna red de casa.", "This PC isn't connected to a home network."),
                    cx,
                ))
                .into_any_element(),
        };
        rows.push(shown);
    }
    let note = m.phone_error.clone().unwrap_or_else(|| {
        tr(
            "La primera vez, Windows pregunta si lo permites: acepta en «Redes privadas». Sólo funciona dentro de tu red. El código da el control de tu directo: no lo enseñes en pantalla.",
            "The first time, Windows asks if you allow it: accept for “Private networks”. It only works inside your network. The code gives control of your stream: don't show it on screen.",
        )
        .into()
    });
    group(tr("Control desde el celular", "Phone control"), rows, cx).child(footnote(note, cx))
}
