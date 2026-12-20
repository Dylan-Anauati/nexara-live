//! El celular como cámara, con la app entera. No se escucha en la red: en las
//! pruebas el motor sólo abre en 127.0.0.1.

use super::{frame, open};
use crate::config::SourceKind;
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
    cx.update_window(window, |_, window, cx| {
        window.close_dialog(cx);
        frame(window, cx);
        frame(window, cx);
    })
    .unwrap();
    let mut cx = VisualTestContext::from_window(window, cx);
    assert!(cx.debug_bounds("mixer-phone").is_some());
    assert!(cx.debug_bounds("source-state-0").is_some(), "y su estado, en Fuentes");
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
    assert_eq!(phone_camera::state(Status::Waiting).0, "Esperando al celular…");
    assert_eq!(phone_camera::state(Status::Connected { since: now }).0, "Conectado · wifi");
    assert_eq!(phone_camera::state(Status::Lost { since: now }).0, "Sin señal");
}
