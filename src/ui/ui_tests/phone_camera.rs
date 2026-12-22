//! El celular como cámara, con la app entera. No se escucha en la red: en las
//! pruebas el motor sólo abre en 127.0.0.1.

use super::{frame, open, open_shell, test_config};
use crate::config::{Platform, Scene, Source, SourceKind};
use crate::ui::phone_camera::{self, Pairing};
use crate::ui::{dialogs, main_view};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, VisualTestContext};

type Main = Entity<main_view::MainView>;

fn add(cx: &mut TestAppContext, window: AnyWindowHandle, main: &Main) {
    cx.update_window(window, |_, window, cx| {
        main.update(cx, |m, cx| dialogs::add_source(m, dialogs::NewSource::Phone, window, cx));
        frame(window, cx);
    })
    .unwrap();
}

fn phones(cx: &mut TestAppContext, main: &Main) -> usize {
    main.read_with(cx, |m, _| m.config.active_scene().sources.iter().filter(|s| s.kind == SourceKind::Phone).count())
}

#[gpui_kit::test]
fn adding_the_phone_shows_the_code(cx: &mut TestAppContext) {
    let (window, main) = open(cx);
    main_view::EXCLUDED.take();
    add(cx, window, &main);
    cx.update_window(window, |_, window, cx| assert!(window.has_active_dialog(cx))).unwrap();
    assert_eq!(phones(cx, &main), 1);
    assert_eq!(main.read_with(cx, |m, _| m.config.phone_camera.key.len()), 64);
    let id = window.window_id();
    assert_eq!(main_view::EXCLUDED.take(), [(id, true)], "el código no sale en las capturas");
    // Quitar la opción general con el código abierto no lo deja a la vista.
    main.update(cx, |m, cx| m.set_hide_window(false, cx));
    cx.run_until_parked();
    assert_eq!(main_view::EXCLUDED.take(), [(id, true)]);
    cx.update_window(window, |_, window, cx| {
        window.close_dialog(cx);
        frame(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| frame(window, cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(main_view::EXCLUDED.take(), [(id, false)], "al cerrarlo, todo vuelve a como estaba");
    main.update(cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn unpairing_cuts_and_changes_the_code(cx: &mut TestAppContext) {
    let (window, main) = open(cx);
    add(cx, window, &main);
    let before = main.read_with(cx, |m, _| m.config.phone_camera.key.clone());
    main.update(cx, |m, cx| m.unpair_phone(cx));
    let after = main.read_with(cx, |m, _| m.config.phone_camera.key.clone());
    assert_eq!(after.len(), 64);
    assert_ne!(before, after);
    main.read_with(cx, |m, _| {
        assert!(!m.engine.phone().is_linked_with(&before) && m.engine.phone().is_linked_with(&after), "el motor ya usa el nuevo");
    });
    main.update(cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn the_other_app_details_are_hidden_until_asked(cx: &mut TestAppContext) {
    let (window, main) = open(cx);
    add(cx, window, &main);
    let ticker = main.read_with(cx, |m, _| m.ticker.clone());
    let view = cx.update(|cx| cx.new(|cx| Pairing::new(main.clone(), &ticker, cx)));
    view.read_with(cx, |v, cx| assert!(v.other_app(cx).is_none()));
    view.update(cx, |v, cx| v.toggle_others(cx));
    let password = view.read_with(cx, |v, cx| v.other_app(cx).expect("a la vista").password);
    let key = main.read_with(cx, |m, _| m.config.phone_camera.key.clone());
    assert_eq!(password, ::phone_camera::pairing::other_app_password(&key));
    assert!(!key.contains(&password), "no es un trozo de la clave del código");
    main.update(cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
#[cfg_attr(not(debug_assertions), ignore = "los selectores de depuración sólo existen en debug")]
fn phone_volume_is_in_the_mixer(cx: &mut TestAppContext) {
    let (window, main) = open(cx);
    {
        let mut cx = VisualTestContext::from_window(window, cx);
        assert!(cx.debug_bounds("mixer-phone").is_none(), "sin la fuente no hace falta");
    }
    add(cx, window, &main);
    // Alto, para que la fila quede a la vista.
    main.update(cx, |m, _| m.config.ui.dock_height = 600.);
    cx.update_window(window, |_, window, cx| {
        window.close_dialog(cx);
        frame(window, cx);
        frame(window, cx);
    })
    .unwrap();
    let mut cx = VisualTestContext::from_window(window, cx);
    assert!(cx.debug_bounds("mixer-phone").is_some());
    assert!(cx.debug_bounds("source-state-0").is_some(), "y su estado, en Fuentes");
    let listen = cx.debug_bounds("listen-phone").expect("se puede escuchar").center();
    let listened = |cx: &mut VisualTestContext| main.read_with(cx, |m, _| m.engine.phone().audio.listened());
    assert!(!listened(&mut cx), "de entrada, no");
    cx.simulate_click(listen, Default::default());
    assert!(listened(&mut cx));
    cx.simulate_click(listen, Default::default());
    assert!(!listened(&mut cx));
    let clean = cx.debug_bounds("clean-phone").expect("filtro de voz").center();
    main.read_with(&cx, |m, _| assert!(m.config.phone_camera.clean, "de fábrica, con filtro"));
    cx.simulate_click(clean, Default::default());
    main.read_with(&cx, |m, _| assert!(!m.config.phone_camera.clean));
    main.update(&mut cx, |m, cx| {
        m.config.phone_camera.volume = 0.4;
        m.phone_sound_changed(cx);
        assert!(m.engine.phone().audible());
        assert_eq!(m.phone_slider.read(cx).value().start(), 0.4);
        m.config.phone_camera.muted = true;
        m.phone_sound_changed(cx);
        assert!(!m.engine.phone().audible());
        m.engine.shutdown();
    });
}

#[gpui_kit::test]
fn only_one_phone_source_per_scene(cx: &mut TestAppContext) {
    let (window, main) = open(cx);
    add(cx, window, &main);
    let first = main.read_with(cx, |m, _| m.selected);
    let key = main.read_with(cx, |m, _| m.config.phone_camera.key.clone());
    main.update(cx, |m, _| m.selected = None);
    add(cx, window, &main);
    assert_eq!(phones(cx, &main), 1);
    main.read_with(cx, |m, _| {
        assert_eq!(m.selected, first, "enseña la que ya está");
        assert_eq!(m.config.phone_camera.key, key, "y no cambia el código");
    });
    main.update(cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn the_state_says_what_happens(cx: &mut TestAppContext) {
    use crate::engine::phone::Status;
    let _ = cx;
    let now = std::time::Instant::now();
    let local = crate::engine::phone::Route::Local;
    assert_eq!(phone_camera::state(Status::Waiting, local).0, "Esperando al celular…");
    assert_eq!(phone_camera::state(Status::Connected { since: now }, local).0, "Conectado · wifi");
    assert_eq!(phone_camera::state(Status::Lost { since: now }, local).0, "Sin señal");
}

#[gpui_kit::test]
fn route_is_shown_in_sources(cx: &mut TestAppContext) {
    use crate::engine::phone::{Route, Status};
    let _ = cx;
    let now = std::time::Instant::now();
    assert_eq!(phone_camera::state(Status::Connected { since: now }, Route::Direct).0, "Conectado · directo");
    assert_eq!(phone_camera::state(Status::Connected { since: now }, Route::Local).0, "Conectado · wifi");
    assert_eq!(phone_camera::state(Status::Waiting, Route::Direct).0, "Esperando al celular…", "la ruta sólo cuenta conectado");
}

#[gpui_kit::test]
fn going_out_keeps_the_pc_awake_until_turned_off(cx: &mut TestAppContext) {
    let (window, main) = open(cx);
    add(cx, window, &main);
    main.update(cx, |m, cx| {
        m.tick(cx);
        assert!(!m.keeps_awake(), "sin directo ni celular, puede dormir");
        m.set_going_out(true, cx);
        for _ in 0..3 {
            m.tick(cx);
            assert!(m.keeps_awake(), "esperando al celular");
        }
        m.set_going_out(false, cx);
        m.tick(cx);
        assert!(!m.keeps_awake(), "hasta apagarlo a mano");
        m.engine.shutdown();
    });
}

#[gpui_kit::test]
fn going_out_checklist(cx: &mut TestAppContext) {
    use crate::engine::phone::Route;
    let (window, main) = open(cx);
    let list = |cx: &mut TestAppContext| main.read_with(cx, |m, _| m.going_out_checklist());
    let labels: Vec<_> = list(cx).into_iter().map(|(l, _)| l).collect();
    assert_eq!(labels, ["Celular emparejado", "Conexión probada desde la calle", "Destinos listos", "Servicio de encuentro alcanzable"]);
    let ticks = |cx: &mut TestAppContext| list(cx).into_iter().map(|(_, ok)| ok).collect::<Vec<_>>();
    assert_eq!(ticks(cx), [false, false, false, false]);
    add(cx, window, &main);
    main.update(cx, |m, _| {
        let dest = m.config.destinations.iter_mut().find(|d| d.platform == Platform::Instagram).unwrap();
        (dest.server, dest.key, dest.enabled) = ("rtmp://127.0.0.1:9/live".into(), "test".into(), true);
        m.engine.phone().set_online(true);
    });
    assert_eq!(ticks(cx), [true, false, true, true]);
    main.update(cx, |m, cx| {
        m.engine.phone().pretend_connected(Route::Direct);
        m.tick(cx);
    });
    assert_eq!(ticks(cx), [true, true, true, true], "se apunta al conectarse por internet");
    main.update(cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn the_pc_mic_is_muted_outside_and_restored(cx: &mut TestAppContext) {
    use crate::engine::phone::Route;
    let (window, main) = open(cx);
    add(cx, window, &main);
    main.update(cx, |m, cx| {
        assert!(m.config.phone_camera.mute_pc_outside, "sí de fábrica");
        m.config.audio.mic_muted = false;
        m.engine.phone().pretend_connected(Route::Direct);
        m.tick(cx);
        assert!(m.config.audio.mic_muted, "en la calle, silenciado");
        m.engine.phone().pretend_connected(Route::Local);
        m.tick(cx);
        assert!(!m.config.audio.mic_muted, "vuelve a como estaba");
        m.config.audio.mic_muted = true;
        m.engine.phone().pretend_connected(Route::Direct);
        m.tick(cx);
        m.engine.phone().pretend_connected(Route::Local);
        m.tick(cx);
        assert!(m.config.audio.mic_muted, "si ya estaba silenciado, sigue así");
        m.config.audio.mic_muted = false;
        m.config.phone_camera.mute_pc_outside = false;
        m.engine.phone().pretend_connected(Route::Direct);
        m.tick(cx);
        assert!(!m.config.audio.mic_muted, "con la opción quitada, no lo toca");
        m.engine.shutdown();
    });
}

#[gpui_kit::test]
fn other_app_says_where_it_works(cx: &mut TestAppContext) {
    let (window, main) = open(cx);
    add(cx, window, &main);
    let ticker = main.read_with(cx, |m, _| m.ticker.clone());
    let view = cx.update(|cx| cx.new(|cx| Pairing::new(main.clone(), &ticker, cx)));
    view.update(cx, |v, cx| v.toggle_others(cx));
    let app = view.read_with(cx, |v, cx| v.other_app(cx).unwrap());
    assert_eq!((app.public, app.works), (None, "Sólo en el wifi de casa"));
    main.read_with(cx, |m, _| m.engine.phone().set_public(Some("203.0.113.5:4548".parse().unwrap())));
    let app = view.read_with(cx, |v, cx| v.other_app(cx).unwrap());
    assert_eq!((app.public.as_deref(), app.works), (Some("srt://203.0.113.5:4548"), "Sirve también en la calle"));
    main.update(cx, |m, _| m.engine.shutdown());
}

/// El directo entero: se corta, sale la escena elegida, una raid no la cambia,
/// vuelve sola y, si no vuelve, termina.
#[gpui_kit::test]
fn a_cut_changes_the_scene_and_ends_the_stream(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};
    let mut config = test_config();
    let (mut street, cut, raid) = (Scene::new("Calle"), Scene::new("Vuelvo"), Scene::new("Raid"));
    street.sources = vec![Source::new("Celular", SourceKind::Phone, (1920, 1080))];
    let ids = (street.id, cut.id, raid.id);
    (config.active_scene, config.scenes) = (ids.0, vec![street, cut, raid]);
    (config.phone_camera.cut_scene, config.show.raid.scene) = (Some(ids.1), Some(ids.2));
    let dest = config.destinations.iter_mut().find(|d| d.platform == Platform::Instagram).unwrap();
    (dest.server, dest.key, dest.enabled) = ("rtmp://127.0.0.1:9/live".into(), "test".into(), true);
    let (_, shell) = open_shell(cx, config);
    let main = shell.read_with(cx, |s, _| s.main().clone());
    let show = main.read_with(cx, |m, _| m.show.clone());
    let start = Instant::now();
    let at = |secs: u64| start + Duration::from_secs(secs);
    let pass = |cx: &mut TestAppContext, secs: u64, image: bool| {
        if image {
            main.read_with(cx, |m, _| m.engine.phone().pretend_image(at(secs)));
        }
        show.update(cx, |s, cx| s.watch_phone(at(secs), cx));
        cx.run_until_parked();
        main.read_with(cx, |m, _| m.config.active_scene)
    };
    main.update(cx, |m, _| m.engine.start_stream(&m.config).unwrap());
    assert_eq!(pass(cx, 0, true), ids.0);
    assert_eq!(pass(cx, 4, false), ids.1, "sale la escena elegida");
    show.update(cx, |s, cx| s.raid(Platform::Twitch, "Ana", 50, true, cx));
    cx.run_until_parked();
    assert_eq!(pass(cx, 5, false), ids.1, "una raid no la quita");
    assert_eq!(pass(cx, 6, true), ids.1);
    assert_eq!(pass(cx, 10, true), ids.0, "vuelve sola");
    assert_eq!(pass(cx, 14, false), ids.1);
    assert!(main.read_with(cx, |m, _| m.engine.is_streaming()));
    pass(cx, 14 + 30 * 60, false);
    assert!(!main.read_with(cx, |m, _| m.engine.is_streaming()), "a los 30 minutos termina");
    main.update(cx, |m, _| m.engine.shutdown());
}
