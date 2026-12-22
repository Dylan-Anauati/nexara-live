//! Interacción real con el ratón: los eventos pasan por el hit-testing y el
//! despacho de GPUI, igual que en la app, sobre una ventana headless.

use super::main_view::{HOLD_TO_TOGGLE, Shell};
use crate::config::{Canvas, Config, Source, SourceKind};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AppContext as _, Bounds, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext,
    WindowBounds, WindowOptions, point, px, size,
};

fn config_with_box() -> (Config, u64) {
    let dir = std::env::temp_dir().join(format!("midulive-mouse-test-{}", std::process::id()));
    crate::config::use_test_dir(dir);
    let mut config = Config::default();
    config.audio.mic_enabled = false;
    config.audio.system_enabled = false;
    let canvas = (config.video.width, config.video.height);
    let mut source = Source::new("Caja", SourceKind::Color { rgb: 0xFF0000 }, canvas);
    (source.x, source.y, source.w, source.h) = (200., 200., 480., 270.);
    let id = source.id;
    config.scenes[0].sources.push(source);
    (config, id)
}

/// Punto de pantalla correspondiente a una coordenada de lienzo.
fn on_screen(rect: Bounds<Pixels>, canvas: (u32, u32), x: f32, y: f32) -> gpui_kit::Point<Pixels> {
    let k = f32::from(rect.size.width) / canvas.0 as f32;
    point(rect.origin.x + px(x * k), rect.origin.y + px(y * k))
}

#[gpui_kit::test]
fn dragging_in_the_preview_selects_moves_and_resizes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (config, id) = config_with_box();
    let canvas = (config.video.width, config.video.height);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(1320.), px(860.)),
        })),
        ..WindowOptions::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    // Dos frames: el primero registra la geometría del preview.
    for _ in 0..2 {
        cx.update_window(handle, |_, window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
        .unwrap();
    }
    let rect = shell.read_with(cx, |shell, cx| shell.preview_video_rect(cx)).expect("preview laid out");
    assert!(f32::from(rect.size.width) > 300., "el preview debe tener tamaño útil: {rect:?}");
    let k = canvas.0 as f32 / f32::from(rect.size.width); // px de lienzo por px de pantalla

    let mut cx = VisualTestContext::from_window(handle, cx);
    let none = Modifiers::default();

    // 1) Clic en vacío: nada seleccionado.
    cx.simulate_click(on_screen(rect, canvas, 1500., 900.), none);
    main.read_with(&cx, |m, _| assert_eq!(m.selected, None));

    // 2) Arrastrar la caja 80 px de pantalla a la derecha y 40 hacia abajo.
    let start = on_screen(rect, canvas, 440., 335.);
    let end = point(start.x + px(80.), start.y + px(40.));
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(end, Some(MouseButton::Left), none);
    cx.simulate_mouse_up(end, MouseButton::Left, none);
    main.read_with(&cx, |m, _| {
        assert_eq!(m.selected, Some(id), "el clic sobre la caja la selecciona");
        let s = m.source(id).unwrap();
        assert!((s.x - (200. + 80. * k)).abs() <= 2., "x = {}", s.x);
        assert!((s.y - (200. + 40. * k)).abs() <= 2., "y = {}", s.y);
        assert_eq!((s.w, s.h), (480., 270.), "mover no cambia el tamaño");
    });

    // 3) Tirador inferior derecho: agrandar manteniendo la proporción 16:9.
    let (x, y, w, h) = main.read_with(&cx, |m, _| {
        let s = m.source(id).unwrap();
        (s.x, s.y, s.w, s.h)
    });
    let corner = on_screen(rect, canvas, x + w, y + h);
    let dragged = point(corner.x + px(60.), corner.y + px(10.));
    cx.simulate_mouse_down(corner, MouseButton::Left, none);
    cx.simulate_mouse_move(dragged, Some(MouseButton::Left), none);
    cx.simulate_mouse_up(dragged, MouseButton::Left, none);
    main.read_with(&cx, |m, _| {
        let s = m.source(id).unwrap();
        assert!((s.w - (w + 60. * k)).abs() <= 2., "ancho = {}", s.w);
        assert!((s.w / s.h - 16. / 9.).abs() < 0.01, "proporción = {}", s.w / s.h);
        assert_eq!((s.x, s.y), (x, y), "la esquina opuesta queda fija");
    });

    // 4) Clic fuera de la caja: se deselecciona.
    cx.simulate_click(on_screen(rect, canvas, 1800., 1000.), none);
    main.read_with(&cx, |m, _| assert_eq!(m.selected, None));

    // 5) Doble clic: en vacío no hace nada; en la caja abre sus propiedades.
    let mut double = |x: f32, y: f32| {
        let position = on_screen(rect, canvas, x, y);
        for click_count in [1, 2] {
            cx.simulate_event(gpui_kit::MouseDownEvent { position, button: MouseButton::Left, modifiers: none, click_count, first_mouse: false });
            cx.simulate_event(gpui_kit::MouseUpEvent { position, button: MouseButton::Left, modifiers: none, click_count });
        }
        cx.run_until_parked();
        cx.update(|window, cx| window.has_active_dialog(cx))
    };
    assert!(!double(1800., 1000.));
    assert!(double(x + w / 2., y + h / 2.));
    main.read_with(&cx, |m, _| {
        let s = m.source(id).unwrap();
        assert_eq!((m.selected, s.x, s.y), (Some(id), x, y), "abrirlas no la mueve");
    });
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn stream_shortcut_starts_and_stops_the_broadcast(cx: &mut TestAppContext) {
    use crate::config::{Destination, Platform};
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        cx.bind_keys([gpui_kit::KeyBinding::new("cmd-shift-s", super::ToggleStream, None)]);
    });
    let (mut config, _) = config_with_box();
    config.video.width = 640;
    config.video.height = 360;
    // Destino local sin servidor: basta para comprobar que la emisión arranca y se detiene.
    let mut dest = Destination::new(Platform::Custom);
    dest.server = "rtmp://127.0.0.1:9/live".into();
    dest.key = "prueba".into();
    dest.enabled = true;
    config.destinations = vec![dest];
    let (handle, shell) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Shell::new(config, window, cx))
            })
        })
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    cx.update_window(handle, |_, window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    })
    .unwrap();

    let mut cx = VisualTestContext::from_window(handle, cx);
    cx.simulate_keystrokes("cmd-shift-s");
    main.read_with(&cx, |m, _| assert!(m.engine.is_streaming(), "⇧⌘S debe iniciar la transmisión"));
    cx.simulate_keystrokes("cmd-shift-s");
    main.read_with(&cx, |m, _| assert!(!m.engine.is_streaming(), "⇧⌘S de nuevo la detiene"));
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
#[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
fn holding_the_stream_button_starts_and_stops_the_broadcast(cx: &mut TestAppContext) {
    use crate::config::{Destination, Platform};
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (mut config, _) = config_with_box();
    config.video.width = 640;
    config.video.height = 360;
    let mut dest = Destination::new(Platform::Custom);
    dest.server = "rtmp://127.0.0.1:9/live".into();
    dest.key = "prueba".into();
    dest.enabled = true;
    config.destinations = vec![dest];
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(1320.), px(860.)),
        })),
        ..WindowOptions::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let draw = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
        .unwrap();
    };
    draw(cx);

    let mut cx = VisualTestContext::from_window(handle, cx);
    let button = cx.debug_bounds("toggle-stream").expect("el botón «Iniciar transmisión» está en pantalla");
    assert!(f32::from(button.size.width) > 100. && f32::from(button.size.height) > 24., "{button:?}");
    let redraw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
    };
    // Mantiene pulsado `held` y suelta.
    let hold = |cx: &mut VisualTestContext, at, held| {
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.executor().advance_clock(held);
        cx.run_until_parked();
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    };

    // Un clic, o soltar antes de tiempo, no inicia nada.
    cx.simulate_click(button.center(), Modifiers::default());
    hold(&mut cx, button.center(), HOLD_TO_TOGGLE / 2);
    main.read_with(&cx, |m, _| assert!(!m.engine.is_streaming(), "un clic no basta para emitir"));

    hold(&mut cx, button.center(), HOLD_TO_TOGGLE);
    main.read_with(&cx, |m, _| assert!(m.engine.is_streaming(), "mantener pulsado inicia la transmisión"));

    // El botón pasa a «Detener transmisión» en el mismo sitio: tampoco basta un clic.
    redraw(&mut cx);
    let button = cx.debug_bounds("toggle-stream").expect("el botón sigue en pantalla");
    cx.simulate_click(button.center(), Modifiers::default());
    main.read_with(&cx, |m, _| assert!(m.engine.is_streaming(), "un clic no detiene la transmisión"));
    hold(&mut cx, button.center(), HOLD_TO_TOGGLE);
    main.read_with(&cx, |m, _| assert!(!m.engine.is_streaming(), "mantener pulsado la detiene"));
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

/// Una columna del panel que se reutiliza mientras el panel se rehace (p. ej.
/// el mezclador cuando cambian los destinos en directo) sigue respondiendo a
/// los clics: sus zonas activas se trasladan con ella.
#[gpui_kit::test]
#[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
fn a_reused_dock_column_keeps_its_clicks(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (mut config, _) = config_with_box();
    config.audio.mic_device = Some("AppleUSBAudioEngine:Acme:Micro de prueba:0000:1".into());
    let menu_space = 32. * (crate::engine::devices::list_microphones().len() + 2) as f32;
    config.ui.dock_height = 268. + menu_space;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(1320.), px(860. + menu_space)),
        })),
        ..WindowOptions::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(handle, cx);
    // Sin `refresh`: los frames normales reutilizan lo que no está sucio.
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        })
    };
    draw(&mut cx);
    draw(&mut cx);
    let button = cx.debug_bounds("mixer-mic-device").expect("selector de micrófono en el mezclador");
    for _ in 0..3 {
        // Un frame que rehace el panel y otro que lo reutiliza entero.
        let before = shell.read_with(&cx, |shell, cx| shell.dock_panel_renders(cx));
        shell.update(&mut cx, |s, cx| s.notify_dock(cx));
        draw(&mut cx);
        draw(&mut cx);
        assert_eq!(shell.read_with(&cx, |shell, cx| shell.dock_panel_renders(cx)), before, "las columnas se reutilizan");
    }
    assert_eq!(cx.debug_bounds("mixer-mic-device"), Some(button), "en el mismo sitio");
    cx.simulate_click(button.center(), Modifiers::default());
    draw(&mut cx);
    draw(&mut cx);
    let first = point(button.origin.x + px(40.), button.origin.y + button.size.height + px(20.));
    cx.simulate_click(first, Modifiers::default());
    main.read_with(&cx, |m, _| assert_eq!(m.config.audio.mic_device, None, "el clic llega al menú del mezclador"));
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
#[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
fn choosing_the_microphone_from_the_mixer(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    // Micro desactivado (no se abre ningún dispositivo) y elegido uno que no está conectado.
    let (mut config, _) = config_with_box();
    config.audio.mic_device = Some("AppleUSBAudioEngine:Acme:Micro de prueba:0000:1".into());
    // El menú se desplaza para caber en la ventana. Deja sitio bajo el botón
    // también en equipos con varios micrófonos físicos o virtuales.
    let menu_space = 32. * (crate::engine::devices::list_microphones().len() + 2) as f32;
    config.ui.dock_height = 268. + menu_space;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(1320.), px(860. + menu_space)),
        })),
        ..WindowOptions::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(handle, cx);
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
    };
    draw(&mut cx);
    draw(&mut cx);
    let button = cx.debug_bounds("mixer-mic-device").expect("selector de micrófono en el mezclador");
    cx.simulate_click(button.center(), Modifiers::default());
    draw(&mut cx);
    draw(&mut cx);
    // La primera opción del menú (justo debajo del botón) es siempre «Predeterminado del sistema».
    let first = point(button.origin.x + px(40.), button.origin.y + button.size.height + px(20.));
    cx.simulate_click(first, Modifiers::default());
    main.read_with(&cx, |m, _| assert_eq!(m.config.audio.mic_device, None, "el clic elige el predeterminado"));
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn dragging_the_dock_edge_changes_its_height(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (config, _) = config_with_box();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(1320.), px(860.)),
        })),
        ..WindowOptions::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(handle, cx);
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
    };
    let height = |cx: &mut VisualTestContext| main.read_with(cx, |m, _| m.config.ui.dock_height);
    draw(&mut cx);
    let window_h = cx.update(|window, _| f32::from(window.viewport_size().height));
    let none = Modifiers::default();
    // Borde superior del panel inferior: 268 px de paneles + 28 de barra de estado.
    let drag = |cx: &mut VisualTestContext, from: f32, to: f32| {
        let x = px(600.);
        cx.simulate_mouse_down(point(x, px(from)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(x, px(from - 4.)), Some(MouseButton::Left), none);
        cx.simulate_mouse_move(point(x, px(to)), Some(MouseButton::Left), none);
        cx.simulate_mouse_up(point(x, px(to)), MouseButton::Left, none);
        draw(cx);
    };
    let edge = window_h - 268. - 28.;

    // Subir el borde 100 px agranda el panel 100 px.
    drag(&mut cx, edge, edge - 100.);
    assert_eq!(height(&mut cx), 368.);

    // No baja del mínimo.
    drag(&mut cx, edge - 100., window_h - 10.);
    assert_eq!(height(&mut cx), 160.);

    // Ni deja el preview sin sitio.
    drag(&mut cx, window_h - 160. - 28., 0.);
    assert_eq!(height(&mut cx), window_h - 40. - 28. - 140.);

    // Doble clic: altura por defecto.
    let edge = point(px(600.), px(140. + 40.));
    cx.simulate_event(gpui_kit::MouseDownEvent { position: edge, button: MouseButton::Left, modifiers: none, click_count: 1, first_mouse: false });
    cx.simulate_event(gpui_kit::MouseUpEvent { position: edge, button: MouseButton::Left, modifiers: none, click_count: 1 });
    cx.simulate_event(gpui_kit::MouseDownEvent { position: edge, button: MouseButton::Left, modifiers: none, click_count: 2, first_mouse: false });
    cx.simulate_event(gpui_kit::MouseUpEvent { position: edge, button: MouseButton::Left, modifiers: none, click_count: 2 });
    assert_eq!(height(&mut cx), 0.);
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

/// Con los dos lienzos a la vista van uno al lado del otro, a la misma altura,
/// y un clic en cualquiera de ellos lo convierte en el que se edita.
#[gpui_kit::test]
fn clicking_a_canvas_in_the_preview_edits_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (mut config, _) = config_with_box();
    config.vertical.enabled = true;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(1320.), px(860.)),
        })),
        ..WindowOptions::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    for _ in 0..2 {
        cx.update_window(handle, |_, window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
        .unwrap();
    }
    let rect = |canvas| shell.read_with(cx, |shell, cx| shell.preview_canvas_rect(canvas, cx)).expect("lienzo visible");
    let (horizontal, vertical) = (rect(Canvas::Main), rect(Canvas::Vertical));
    assert_eq!(horizontal.size.height, vertical.size.height, "misma altura");
    assert!(horizontal.right() < vertical.left(), "uno al lado del otro: {horizontal:?} {vertical:?}");
    let aspect = |r: Bounds<Pixels>| f32::from(r.size.width) / f32::from(r.size.height);
    assert!((aspect(horizontal) - 16. / 9.).abs() < 0.01 && (aspect(vertical) - 9. / 16.).abs() < 0.01);

    let mut cx = VisualTestContext::from_window(handle, cx);
    cx.simulate_click(vertical.center(), Modifiers::default());
    main.read_with(&cx, |m, _| assert_eq!(m.editing_canvas(), Canvas::Vertical));
    cx.simulate_click(horizontal.center(), Modifiers::default());
    main.read_with(&cx, |m, _| assert_eq!(m.editing_canvas(), Canvas::Main));
}

#[gpui_kit::test]
#[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
fn simple_mode_sets_up_a_stream_and_switches_to_advanced(cx: &mut TestAppContext) {
    use super::simple::Slot;
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (mut config, _) = config_with_box();
    config.scenes[0].sources.clear();
    config.ui.simple = true;
    config.audio.mic_enabled = false;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size: size(px(1320.), px(860.)) })),
        ..Default::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(handle, cx);
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        })
    };
    draw(&mut cx);
    for shown in ["panel-Qué emitir", "panel-Destinos", "panel-Controles", "toggle-stream", "simple-screen", "simple-camera"] {
        assert!(cx.debug_bounds(shown).is_some(), "falta {shown}");
    }
    for hidden in ["panel-Escenas", "panel-Fuentes", "panel-Mezclador de audio", "transition"] {
        assert!(cx.debug_bounds(hidden).is_none(), "sobra {hidden}");
    }

    // Se elige pantalla y cámara; cambiar de cámara conserva dónde estaba.
    let camera = |id: &str| Some((id.to_string(), SourceKind::Camera { device_id: id.into() }));
    main.update(&mut cx, |m, cx| {
        m.set_slot(Slot::Camera, camera("a"), cx);
        m.set_slot(Slot::Screen, Some(("Pantalla".into(), SourceKind::Display { display_id: 0, show_cursor: true, uuid: None })), cx);
        m.config.active_scene_mut().sources[1].x = 12.;
        m.set_slot(Slot::Camera, camera("b"), cx);
        let sources = &m.config.active_scene().sources;
        assert_eq!(sources.len(), 2);
        assert!(Slot::Screen.holds(&sources[0].kind), "la pantalla va detrás");
        assert_eq!((sources[1].name.as_str(), sources[1].x), ("b", 12.));
        m.set_slot(Slot::Screen, None, cx);
        assert_eq!(m.config.active_scene().sources.len(), 1);
    });

    #[cfg(windows)]
    for hidden in [true, false] {
        draw(&mut cx);
        let switch = cx.debug_bounds("simple-hide").expect("ocultar esta app").center();
        cx.simulate_click(switch, Modifiers::none());
        main.read_with(&cx, |m, _| assert_eq!(m.config.ui.hide_window, hidden));
    }

    // El botón de la barra superior enseña el modo avanzado con la misma escena.
    let toggle = cx.debug_bounds("mode-toggle").expect("botón de modo").center();
    cx.simulate_click(toggle, Modifiers::none());
    draw(&mut cx);
    assert!(cx.debug_bounds("panel-Fuentes").is_some());
    assert!(cx.debug_bounds("panel-Qué emitir").is_none());
    main.read_with(&cx, |m, _| {
        assert!(!m.config.ui.simple);
        assert_eq!(m.config.active_scene().sources.len(), 1);
    });
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

/// La barra superior mueve la ventana también en los frames que la reutilizan
/// de la caché, que son casi todos.
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn a_reused_top_bar_still_drags_the_window(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (config, _) = config_with_box();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size: size(px(1320.), px(860.)) })),
        ..WindowOptions::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(handle, cx);
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        })
    };
    draw(&mut cx);
    cx.simulate_mouse_move(point(px(500.), px(20.)), None, Modifiers::default());
    for frame in 0..4 {
        shell.update(&mut cx, |s, cx| s.notify_dock(cx));
        draw(&mut cx);
        let area = cx.update(|window, _| window.window_control_at_mouse());
        assert!(matches!(area, Some(gpui_kit::WindowControlArea::Drag)), "frame {frame}: {area:?}");
    }
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

/// Los paneles salen a su propia ventana arrastrando el título (o con el
/// botón), y vuelven al cerrarla. Lo que abren sale en la ventana principal.
#[gpui_kit::test]
#[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
fn panels_float_in_their_own_window_and_come_back(cx: &mut TestAppContext) {
    use crate::config::DockPanel;
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (mut config, _) = config_with_box();
    config.audio.mic_enabled = true;
    // Sin el botón «Lanzar la transición»: el de Ajustes cabe sin desplazar la ventana flotante.
    config.transition.kind = crate::config::TransitionKind::Cut;
    config.ui.dock_columns = vec![190., 220., 230., 220., 200., 236.];
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size: size(px(1320.), px(860.)) })),
        ..WindowOptions::default()
    };
    let (home, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(home, cx);
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        for _ in 0..2 {
            cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
    };
    let floating = |cx: &VisualTestContext| {
        main.read_with(cx, |m, _| m.config.ui.floating.iter().map(|f| f.panel).collect::<Vec<_>>())
    };
    let drag = |cx: &mut VisualTestContext, title: &'static str, to: gpui_kit::Point<Pixels>| {
        let from = cx.debug_bounds(title).expect("título del panel").center();
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(from + point(px(12.), px(4.)), Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    };
    draw(&mut cx);
    let sources = cx.debug_bounds("panel-Fuentes").expect("fuentes").size.width;

    // Soltarlo sobre los propios paneles no hace nada.
    let same = cx.debug_bounds("panel-Destinos").expect("destinos").center();
    drag(&mut cx, "panel-title-Mezclador de audio", same);
    assert!(floating(&cx).is_empty());

    // Fuera de la ventana, sale a la suya y los demás ocupan su hueco.
    drag(&mut cx, "panel-title-Mezclador de audio", point(px(1500.), px(300.)));
    assert_eq!(floating(&cx), [DockPanel::Mixer]);
    let saved = main.read_with(&cx, |m, _| m.config.ui.floating[0]);
    assert_eq!((saved.x, saved.y), (1440., 284.), "bajo el puntero");
    draw(&mut cx);
    assert_eq!(cx.windows().len(), 2);
    assert!(cx.debug_bounds("panel-title-Mezclador de audio").is_none());
    assert!(cx.debug_bounds("panel-Fuentes").expect("fuentes").size.width > sources);

    // El mezclador y sus vúmetros están en la otra ventana.
    let mixer = cx.windows().into_iter().find(|w| *w != home).expect("ventana del mezclador");
    let mut float = VisualTestContext::from_window(mixer, &cx);
    draw(&mut float);
    assert!(float.debug_bounds("panel-Mezclador de audio").is_some());
    let track = shell.read_with(&float, |s, _| s.meter_slots()[0]).expect("vúmetro").0;
    assert!(f32::from(track.right()) < 380., "{track:?}");

    // Ocultar la app de las capturas vale para todas sus ventanas, se pulse donde se pulse.
    for hidden in [true, false] {
        super::main_view::EXCLUDED.take();
        main.update(&mut cx, |m, cx| m.set_hide_window(hidden, cx));
        cx.run_until_parked();
        let reached = super::main_view::EXCLUDED.take();
        assert_eq!(reached.len(), 2);
        assert!([home.window_id(), mixer.window_id()].iter().all(|id| reached.contains(&(*id, hidden))), "{reached:?}");
    }

    // Se vuelve a poner con el botón, y los anchos guardados no se pierden.
    let back = float.debug_bounds("panel-float-Mezclador de audio").expect("botón").center();
    float.simulate_click(back, Modifiers::none());
    float.run_until_parked();
    draw(&mut cx);
    assert_eq!(cx.windows().len(), 1);
    assert_eq!(cx.debug_bounds("panel-Fuentes").expect("fuentes").size.width, sources);

    // Ajustes desde los controles flotantes: en su ventana.
    let out = cx.debug_bounds("panel-float-Controles").expect("botón").center();
    cx.simulate_click(out, Modifiers::none());
    draw(&mut cx);
    let controls = cx.windows().into_iter().find(|w| *w != home).expect("ventana de los controles");
    let mut float = VisualTestContext::from_window(controls, &cx);
    draw(&mut float);
    let settings = float.debug_bounds("open-controls-settings").expect("ajustes").center();
    float.simulate_click(settings, Modifiers::none());
    let ajustes = crate::ui::ui_tests::settings_window(&mut cx, &main);
    assert_eq!(cx.windows().len(), 3);
    cx.update_window(ajustes, |_, window, _| window.remove_window()).unwrap();

    // Cerrar la ventana también lo devuelve.
    float.simulate_close();
    float.run_until_parked();
    assert!(floating(&cx).is_empty());
    assert_eq!(cx.windows().len(), 1);

    // Y arrastrarla sobre los paneles: se resalta la zona y, al soltar, vuelve.
    main.update(&mut cx, |m, cx| m.float_panel(DockPanel::Mixer, point(px(1500.), px(50.)), cx));
    draw(&mut cx);
    let (away, over) = (Some(point(px(600.), px(200.))), Some(point(px(600.), px(750.))));
    shell.update(&mut cx, |s, cx| s.drag_float(over, cx));
    draw(&mut cx);
    assert!(cx.debug_bounds("redock-zone").is_some());
    shell.update(&mut cx, |s, cx| s.drag_float(away, cx));
    draw(&mut cx);
    assert!(cx.debug_bounds("redock-zone").is_none());
    shell.update(&mut cx, |s, cx| s.drop_float(DockPanel::Mixer, away, cx));
    assert_eq!(floating(&cx), [DockPanel::Mixer], "lejos de los paneles sigue fuera");
    shell.update(&mut cx, |s, cx| s.drop_float(DockPanel::Mixer, over, cx));
    draw(&mut cx);
    assert!(floating(&cx).is_empty());
    assert_eq!(cx.windows().len(), 1);

    // Con todos fuera no queda hueco; en el otro modo se cierran los que no tiene.
    main.update(&mut cx, |m, cx| {
        for panel in DockPanel::ALL {
            m.float_panel(panel, point(px(50.), px(50.)), cx);
        }
    });
    draw(&mut cx);
    assert_eq!(cx.windows().len(), 7);
    assert!(cx.debug_bounds("panel-Fuentes").is_none());
    main.update(&mut cx, |m, cx| m.set_simple(true, cx));
    draw(&mut cx);
    assert_eq!(cx.windows().len(), 3, "destinos y controles");
    assert!(cx.debug_bounds("panel-Qué emitir").is_some());
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

/// Los paneles se ordenan arrastrando el título: una línea marca el puesto.
#[gpui_kit::test]
#[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
fn panels_are_reordered_by_dragging_their_title(cx: &mut TestAppContext) {
    use crate::config::DockPanel::{self, *};
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (mut config, _) = config_with_box();
    config.ui.dock_columns = vec![190., 220., 230., 220., 200., 236.];
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size: size(px(1320.), px(860.)) })),
        ..WindowOptions::default()
    };
    let (home, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(home, cx);
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        for _ in 0..2 {
            cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
    };
    // De izquierda a derecha, según lo pintado.
    let shown = |cx: &mut VisualTestContext| -> Vec<DockPanel> {
        let mut at: Vec<_> = DockPanel::ALL
            .into_iter()
            .chain([Setup])
            .filter_map(|p| Some((cx.debug_bounds(Box::leak(format!("panel-{}", p.title().0).into_boxed_str()))?.left(), p)))
            .collect();
        at.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        at.into_iter().map(|(_, p)| p).collect()
    };
    let press = |cx: &mut VisualTestContext, title: &'static str, to: gpui_kit::Point<Pixels>| {
        let from = cx.debug_bounds(title).expect("título del panel").center();
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(from + point(px(12.), px(4.)), Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    };
    draw(&mut cx);
    assert_eq!(shown(&mut cx), [Scenes, Sources, Mixer, Destinations, Activity, Controls]);
    let width = cx.debug_bounds("panel-Controles").expect("controles").size.width;

    // Controles, al principio: se marca el puesto y, al soltar, cambia.
    let first = point(px(20.), cx.debug_bounds("panel-Escenas").expect("escenas").center().y);
    press(&mut cx, "panel-title-Controles", first);
    draw(&mut cx);
    assert!(cx.debug_bounds("panel-insert").is_some());
    cx.simulate_mouse_up(first, MouseButton::Left, Modifiers::none());
    draw(&mut cx);
    assert_eq!(shown(&mut cx), [Controls, Scenes, Sources, Mixer, Destinations, Activity]);
    assert!(cx.debug_bounds("panel-insert").is_none());
    assert_eq!(cx.debug_bounds("panel-Controles").expect("controles").size.width, width, "conserva su ancho");

    // Sobre su propio hueco no cambia nada, ni se marca.
    let own = cx.debug_bounds("panel-Fuentes").expect("fuentes").center() + point(px(30.), px(0.));
    press(&mut cx, "panel-title-Fuentes", own);
    draw(&mut cx);
    assert!(cx.debug_bounds("panel-insert").is_none());
    cx.simulate_mouse_up(own, MouseButton::Left, Modifiers::none());
    draw(&mut cx);
    assert_eq!(shown(&mut cx), [Controls, Scenes, Sources, Mixer, Destinations, Activity]);

    // Uno flotante vuelve al puesto donde se suelta: aquí, el último.
    main.update(&mut cx, |m, cx| m.float_panel(Scenes, point(px(1500.), px(50.)), cx));
    draw(&mut cx);
    let last = Some(point(px(1310.), px(750.)));
    shell.update(&mut cx, |s, cx| s.drag_float(last, cx));
    draw(&mut cx);
    assert!(cx.debug_bounds("panel-insert").is_some());
    shell.update(&mut cx, |s, cx| s.drop_float(Scenes, last, cx));
    draw(&mut cx);
    assert_eq!(shown(&mut cx), [Controls, Sources, Mixer, Destinations, Activity, Scenes]);

    // En el modo simple, también.
    main.update(&mut cx, |m, cx| m.set_simple(true, cx));
    draw(&mut cx);
    assert_eq!(shown(&mut cx), [Setup, Controls, Destinations]);
    let end = last.unwrap();
    press(&mut cx, "panel-title-Qué emitir", end);
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    draw(&mut cx);
    assert_eq!(shown(&mut cx), [Controls, Destinations, Setup]);
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

/// El chat del panel lateral se saca arrastrando su título y vuelve con su botón.
#[gpui_kit::test]
#[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
fn the_chat_is_dragged_out_by_its_title(cx: &mut TestAppContext) {
    use crate::config::DockPanel;
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (mut config, _) = config_with_box();
    config.kick_channel = "canal".into();
    config.ui.twitch_panel = true;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size: size(px(1320.), px(860.)) })),
        ..WindowOptions::default()
    };
    let (home, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(home, cx);
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        for _ in 0..2 {
            cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
    };
    draw(&mut cx);
    let from = cx.debug_bounds("side-title").expect("título del chat").center();
    let to = point(px(400.), px(300.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(from + point(px(12.), px(4.)), Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    let floating = main.read_with(&cx, |m, _| m.config.ui.floating.clone());
    assert_eq!(floating.iter().map(|f| (f.panel, f.x, f.y)).collect::<Vec<_>>(), [(DockPanel::Chat, 340., 284.)], "bajo el puntero");
    draw(&mut cx);
    assert!(cx.debug_bounds("side-title").is_none(), "el hueco es para la vista previa");

    let chat = cx.windows().into_iter().find(|w| *w != home).expect("ventana del chat");
    let mut float = VisualTestContext::from_window(chat, &cx);
    draw(&mut float);
    let back = float.debug_bounds("side-float").expect("botón").center();
    float.simulate_click(back, Modifiers::none());
    draw(&mut cx);
    assert_eq!(cx.windows().len(), 1);
    assert!(cx.debug_bounds("side-title").is_some());
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn the_color_square_opens_a_picker(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let (config, id) = config_with_box();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size: size(px(1320.), px(860.)) })),
        ..WindowOptions::default()
    };
    let (handle, shell) = cx
        .update(|cx| gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx))))
        .expect("open window");
    let main = shell.read_with(cx, |shell, _| shell.main().clone());
    let mut cx = VisualTestContext::from_window(handle, cx);
    let none = Modifiers::default();
    let draw = |cx: &mut VisualTestContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
    };
    let color = |cx: &VisualTestContext| {
        main.read_with(cx, |m, _| match m.source(id).unwrap().kind {
            SourceKind::Color { rgb } => rgb,
            _ => panic!("no es un color"),
        })
    };
    draw(&mut cx);
    cx.update(|window, cx| main.update(cx, |m, cx| super::dialogs::edit_source(m, id, window, cx)));
    draw(&mut cx);
    assert!(cx.debug_bounds("color-square").is_none(), "cerrado hasta pulsar el cuadro");
    let swatch = cx.debug_bounds("color-swatch").expect("el cuadro del color");
    cx.simulate_click(swatch.center(), none);
    draw(&mut cx);

    // Arrastrar el tono del rojo al otro extremo del medio: cian.
    let hue = cx.debug_bounds("color-hue").expect("el selector, abierto");
    let start = point(hue.origin.x + px(20.), hue.center().y);
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(point(start.x + px(10.), start.y), Some(MouseButton::Left), none);
    draw(&mut cx);
    cx.simulate_mouse_move(hue.center(), Some(MouseButton::Left), none);
    cx.simulate_mouse_up(hue.center(), MouseButton::Left, none);
    draw(&mut cx);
    let [r, g, b] = [16, 8, 0].map(|shift| color(&cx) >> shift & 0xFF);
    assert!(r < 8 && g > 248 && b > 248, "{r} {g} {b}");

    // La esquina de abajo es negro, y el tono no se pierde.
    let square = cx.debug_bounds("color-square").unwrap();
    cx.simulate_click(point(square.center().x, square.bottom() - px(0.2)), none);
    draw(&mut cx);
    assert!(color(&cx) < 0x030303, "{:06X}", color(&cx));
    cx.simulate_click(point(square.right() - px(0.2), square.origin.y + px(0.2)), none);
    draw(&mut cx);
    assert!(color(&cx) >> 16 < 8 && color(&cx) & 0xFF > 248, "{:06X}", color(&cx));

    // Y los de siempre, de un clic.
    let ready = cx.debug_bounds("color-ready-3").unwrap();
    cx.simulate_click(ready.center(), none);
    draw(&mut cx);
    assert_eq!(color(&cx), 0x9146FF);
    main.update(&mut cx, |m, _| m.engine.shutdown());
}
