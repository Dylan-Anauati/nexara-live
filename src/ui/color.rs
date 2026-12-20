//! El cuadro de un campo de color: al pulsarlo se elige con el ratón. El campo
//! hexadecimal sigue mandando; esto sólo escribe en él.

use super::parse_hex_color;
use crate::i18n::tr;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::InputState;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

const WIDE: f32 = 232.0;
const TALL: f32 = 140.0;

/// Los de siempre, a un clic: grises, los de las plataformas y unos vivos.
const READY: [u32; 10] = [0xFFFFFF, 0x9CA3AF, 0x14141C, 0x9146FF, 0xFF0033, 0x53FC18, 0x378ADD, 0xFACC15, 0xF97316, 0xEC4899];

/// Tono (0 a 360), saturación y brillo (0 a 1).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsv(f32, f32, f32);

impl Hsv {
    fn rgb(self) -> u32 {
        let Hsv(h, s, v) = self;
        [5.0, 3.0, 1.0].into_iter().fold(0, |rgb, n| {
            let k = (n + h / 60.0) % 6.0;
            let part = v - v * s * k.min(4.0 - k).clamp(0.0, 1.0);
            rgb << 8 | (part * 255.0).round() as u32
        })
    }

    /// El de un color. Un gris no tiene tono, ni el negro saturación: se quedan
    /// los de `self`, para que los tiradores no salten.
    fn follow(self, rgb: u32) -> Self {
        if self.rgb() == rgb {
            return self;
        }
        let [r, g, b] = [16, 8, 0].map(|shift| (rgb >> shift & 0xFF) as f32 / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let range = max - min;
        if range == 0.0 {
            return Hsv(self.0, if max == 0.0 { self.1 } else { 0.0 }, max);
        }
        let side = if max == r {
            ((g - b) / range).rem_euclid(6.0)
        } else if max == g {
            (b - r) / range + 2.0
        } else {
            (r - g) / range + 4.0
        };
        Hsv(side * 60.0, range / max, max)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Square,
    Hue,
}

/// Lo que se arrastra: qué tirador y de qué selector.
#[derive(Clone)]
struct Dragged(EntityId, Part);

/// Lo que sale al pulsar el cuadro.
struct ColorPad {
    input: Entity<InputState>,
    hsv: Hsv,
    _changes: Subscription,
}

impl ColorPad {
    fn new(input: Entity<InputState>, cx: &mut Context<Self>) -> Self {
        let _changes = cx.observe(&input, |_, _, cx| cx.notify());
        Self { input, hsv: Hsv(0.0, 0.0, 0.0), _changes }
    }

    fn pick(&mut self, hsv: Hsv, window: &mut Window, cx: &mut Context<Self>) {
        self.hsv = hsv;
        let hex = format!("#{:06X}", hsv.rgb());
        // `replace_all` avisa del cambio, como si se escribiera.
        if *self.input.read(cx).value() != *hex {
            self.input.update(cx, |input, cx| input.replace_all(hex, window, cx));
        }
        cx.notify();
    }

    fn pick_at(&mut self, part: Part, at: Point<Pixels>, area: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let along = |at: Pixels, from: Pixels, size: Pixels| (f32::from(at - from) / f32::from(size).max(1.0)).clamp(0.0, 1.0);
        let x = along(at.x, area.origin.x, area.size.width);
        let y = along(at.y, area.origin.y, area.size.height);
        let hsv = match part {
            Part::Square => Hsv(self.hsv.0, x, 1.0 - y),
            // Sin llegar a 360, que sería otra vez el 0.
            Part::Hue => Hsv(x * 359.9, self.hsv.1, self.hsv.2),
        };
        self.pick(hsv, window, cx);
    }

    /// Una zona en la que se pulsa o se arrastra.
    fn area(&self, part: Part, tall: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let (seen, own) = (bounds.clone(), cx.entity_id());
        let name = if part == Part::Square { "color-square" } else { "color-hue" };
        div()
            .id(name)
            .debug_selector(move || name.into())
            .relative()
            .w(px(WIDE))
            .h(px(tall))
            .cursor_crosshair()
            .child(canvas(move |area, _, _| seen.set(area), |_, _, _, _| {}).absolute().size_full())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| this.pick_at(part, ev.position, bounds.get(), window, cx)),
            )
            .on_drag(Dragged(own, part), |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| Empty)
            })
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<Dragged>, window, cx| {
                let Dragged(from, dragged) = ev.drag(cx);
                if *from == own && *dragged == part {
                    this.pick_at(part, ev.event.position, ev.bounds, window, cx);
                }
            }))
    }
}

/// El tirador redondo, con su centro en `x`, `y`.
fn knob(x: f32, y: f32, color: u32) -> Div {
    const SIZE: f32 = 14.0;
    div()
        .absolute()
        .left(px(x - SIZE / 2.0))
        .top(px(y - SIZE / 2.0))
        .size(px(SIZE))
        .rounded_full()
        .border_2()
        .border_color(white())
        .shadow_md()
        .bg(rgb(color))
}

impl Render for ColorPad {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(rgb) = parse_hex_color(&self.input.read(cx).value()) {
            self.hsv = self.hsv.follow(rgb);
        }
        let Hsv(h, s, v) = self.hsv;
        let border = cx.theme().border;
        let layer = |angle, from: Hsla, to: Hsla| {
            div().absolute().inset_0().rounded(px(6.)).bg(linear_gradient(angle, linear_color_stop(from, 0.), linear_color_stop(to, 1.)))
        };
        let square = self
            .area(Part::Square, TALL, cx)
            .rounded(px(6.))
            .bg(rgb(Hsv(h, 1.0, 1.0).rgb()))
            .child(layer(90., white(), white().opacity(0.)))
            .child(layer(180., black().opacity(0.), black()))
            .child(knob(s * WIDE, (1.0 - v) * TALL, self.hsv.rgb()));
        let hue = self
            .area(Part::Hue, 14., cx)
            .flex()
            .children((0..6).map(|i| {
                let color = |i: i32| -> Hsla { rgb(Hsv(i as f32 * 60.0, 1.0, 1.0).rgb()).into() };
                div()
                    .flex_1()
                    .h_full()
                    .when(i == 0, |el| el.rounded_l(px(7.)))
                    .when(i == 5, |el| el.rounded_r(px(7.)))
                    .bg(linear_gradient(90., linear_color_stop(color(i), 0.), linear_color_stop(color(i + 1), 1.)))
            }))
            .child(knob(h / 360.0 * WIDE, 7., Hsv(h, 1.0, 1.0).rgb()));
        let ready = READY.into_iter().enumerate().map(|(i, color)| {
            div()
                .id(("color-ready", i))
                .debug_selector(move || format!("color-ready-{i}"))
                .size(px(19.))
                .rounded(px(4.))
                .border_1()
                .border_color(border)
                .bg(rgb(color))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let hsv = this.hsv.follow(color);
                    this.pick(hsv, window, cx);
                }))
        });
        v_flex().gap_3().child(square).child(hue).child(h_flex().justify_between().children(ready))
    }
}

/// La muestra de un campo de color; al pulsarla se abre el selector.
#[derive(IntoElement)]
pub(super) struct ColorSwatch {
    input: Entity<InputState>,
    size: f32,
}

impl ColorSwatch {
    pub(super) fn new(input: &Entity<InputState>, size: f32) -> Self {
        Self { input: input.clone(), size }
    }
}

impl RenderOnce for ColorSwatch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.input.entity_id();
        let color = parse_hex_color(&self.input.read(cx).value());
        let input = self.input;
        let pad = window.use_keyed_state(("color-pad", id), cx, |_, cx| ColorPad::new(input, cx));
        let swatch = Button::new(("color-swatch", id))
            .p_0()
            .size(px(self.size))
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .tooltip(tr("Elegir el color", "Pick the color"))
            .when_some(color, |el, color| el.bg(rgb(color)));
        div().flex_none().size(px(self.size)).debug_selector(|| "color-swatch".into()).child(
            Popover::new(("color-popover", id)).trigger(swatch).content(move |_, _, _| pad.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn colors_survive_the_trip() {
        let start = Hsv(0.0, 0.0, 0.0);
        for rgb in READY.into_iter().chain([0xFF0000, 0x00FF00, 0x0000FF, 0x123456, 0xFEDCBA, 0x000000]) {
            assert_eq!(start.follow(rgb).rgb(), rgb, "{rgb:06X}");
        }
        assert_eq!(Hsv(200.0, 0.5, 0.8).follow(0x808080).0, 200.0, "un gris conserva el tono");
        assert_eq!(Hsv(200.0, 0.5, 0.8).follow(0), Hsv(200.0, 0.5, 0.0), "y el negro, también la saturación");
    }
}
