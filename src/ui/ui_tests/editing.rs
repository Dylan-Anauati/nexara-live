//! Deshacer y rehacer, copiar y pegar, y columnas redimensionables del panel inferior.

use super::{frame, open, test_config};
use crate::config::{MouseAction, MouseBinding, Platform, SourceKind};
use crate::ui::main_view::Shell;
use gpui_kit::{AppContext as _, Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowOptions, px, size};

#[gpui_kit::test]
fn undo_and_redo_canvas_scene_and_source_edits(cx: &mut TestAppContext) {
    let (handle, main) = open(cx);
    main.update(cx, |m, cx| {
        let first = m.config.active_scene;
        assert!(!m.can_undo());
        let id = m.add_source("Color".into(), SourceKind::Color { rgb: 0x112233 }, cx);
        m.fit_to_canvas(id, cx); // Parte de «añadir»: no es un paso aparte.
        m.test_drag((960., 540.), (1060., 640.), false, cx);
        m.source_mut(id).unwrap().visible = false;
        m.scene_changed(cx);

        m.undo(cx);
        assert!(m.source(id).unwrap().visible);
        m.undo(cx);
        assert_eq!(m.source(id).unwrap().x, 0., "deshace el arrastre en el lienzo");
        assert_eq!(m.selected, Some(id), "selecciona lo que ha cambiado");
        m.undo(cx);
        assert!(m.source(id).is_none(), "deshace añadir la fuente");
        assert!(!m.can_undo());

        m.redo(cx);
        m.redo(cx);
        m.redo(cx);
        assert!(!m.can_redo());
        let s = m.source(id).unwrap();
        assert_eq!((s.x, s.visible), (100., false));

        // Escenas: crear y renombrar.
        m.add_scene(cx);
        let second = m.config.active_scene;
        m.rename_scene("Pantalla completa".into(), cx);
        m.undo(cx);
        assert_eq!(m.config.active_scene().name, "Escena 2");
        m.undo(cx);
        assert_eq!(m.config.scenes.len(), 1);
        assert_eq!(m.config.active_scene, first, "vuelve a la escena que había");
        m.redo(cx);
        assert_eq!(m.config.active_scene, second);
    });
    cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
}

#[gpui_kit::test]
fn copy_and_paste_sources_and_scenes(cx: &mut TestAppContext) {
    let (handle, main) = open(cx);
    cx.update_window(handle, |_, window, cx| {
        main.update(cx, |m, cx| {
            let first = m.config.active_scene;
            let id = m.add_source("Color".into(), SourceKind::Color { rgb: 0x112233 }, cx);
            assert!(!m.has_clip());

            m.copy_source(id, window, cx);
            m.paste(cx);
            let sources = &m.config.active_scene().sources;
            assert_eq!(sources.len(), 2);
            let copy = &sources[1];
            assert_ne!(copy.id, id);
            assert_eq!(copy.name, "Color (copia)");
            assert_eq!((copy.x, copy.y), (24., 24.), "desplazada para que se vea");
            assert_eq!(m.selected, Some(copy.id));
            let original_ids = [id, copy.id];

            m.copy_scene(first, window, cx);
            m.paste(cx);
            assert_eq!(m.config.scenes.len(), 2);
            assert_ne!(m.config.active_scene, first);
            let pasted = m.config.active_scene();
            assert_eq!(pasted.name, "Escena (copia)");
            assert_eq!(pasted.sources.len(), 2);
            assert!(pasted.sources.iter().all(|s| !original_ids.contains(&s.id)), "ids nuevos");
            assert_ne!(pasted.sources[0].id, pasted.sources[1].id);

            // Pegar también se deshace.
            m.undo(cx);
            assert_eq!(m.config.scenes.len(), 1);
            assert_eq!(m.config.active_scene, first);
            m.undo(cx);
            assert_eq!(m.config.active_scene().sources.len(), 1);
        });
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
}

#[gpui_kit::test]
fn dock_columns_resize_and_are_remembered(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut config = test_config();
    config.ui.dock_columns = vec![260., 300., 300., 300., 300., 220.];
    let (handle, shell) = cx
        .update(|cx| {
            let bounds = Bounds::centered(None, size(px(1500.), px(860.)), cx);
            let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
            gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(config, window, cx)))
        })
        .expect("open window");
    for _ in 0..2 {
        cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
    }
    let (main, columns) = shell.read_with(cx, |shell, cx| (shell.main().clone(), shell.dock_columns(cx)));

    // Se restauran los anchos guardados: las columnas fijas tal cual y el resto llena la ventana.
    let sizes: Vec<f32> = columns.read_with(cx, |c, _| c.sizes().iter().map(|w| f32::from(*w)).collect());
    assert_eq!(sizes.len(), 6);
    assert_eq!((sizes[0], sizes[5]), (260., 220.), "{sizes:?}");
    assert!((sizes.iter().sum::<f32>() - (1500. - 8.)).abs() <= 1., "{sizes:?}");
    assert!((sizes[1] - sizes[2]).abs() <= 1. && (sizes[2] - sizes[3]).abs() <= 1., "{sizes:?}");

    // Arrastrar un divisor guarda los anchos; los mínimos se respetan.
    cx.update_window(handle, |_, window, cx| {
        columns.update(cx, |c, cx| c.resize_panel(0, px(320.), window, cx));
    })
    .unwrap();
    let saved = main.read_with(cx, |m, _| m.config.ui.dock_columns.clone());
    assert_eq!(saved[0], 320., "{saved:?}");
    cx.update_window(handle, |_, window, cx| {
        columns.update(cx, |c, cx| c.resize_panel(0, px(20.), window, cx));
        frame(window, cx);
    })
    .unwrap();
    let saved = main.read_with(cx, |m, _| m.config.ui.dock_columns.clone());
    assert_eq!(saved[0], 140., "{saved:?}");
    main.update(cx, |m, _| m.engine.shutdown());
}

/// Los chats llegan al bot, que los contesta y pone al día el texto en pantalla;
/// lo que se guarda en la escena sigue siendo la plantilla.
#[gpui_kit::test]
fn the_bot_listens_to_the_chat_and_texts_follow_the_stream(cx: &mut TestAppContext) {
    use super::super::activity::Entry;
    use super::super::chat::{Line, Message};
    let dir = tempfile::tempdir().unwrap();
    crate::config::use_test_dir(dir.path().to_path_buf());
    let (_, main) = open(cx);
    let template = "Último: {ultimo_seguidor} · faltan {faltan_seguidores:5}";
    let (chat, activity, bot) = main.update(cx, |m, cx| {
        m.config.bot.enabled = true;
        m.config.bot.block_links = true;
        m.add_source("Meta".into(), SourceKind::Text { text: template.into(), size: 48., rgb: 0 }, cx);
        (m.chat.clone(), m.activity.clone(), m.bot.clone())
    });
    activity.update(cx, |a, cx| a.push([Entry::follow(Platform::Kick, "ana".into())], cx));
    let texts = |scene: &crate::config::Scene| -> Vec<String> {
        scene.sources.iter().filter_map(|s| if let SourceKind::Text { text, .. } = &s.kind { Some(text.clone()) } else { None }).collect()
    };
    main.read_with(cx, |m, _| {
        assert!(texts(m.config.active_scene()).contains(&template.to_string()));
        assert!(texts(&m.engine.scene()).contains(&"Último: ana · faltan 4".to_string()));
    });
    let message = |id: &str, text: &str| {
        Line::Message(Message {
            platform: Platform::Kick,
            id: id.into(),
            author: "1".into(),
            name: "luis".into(),
            color: None,
            text: text.into(),
            action: false,
            badges: Vec::new(),
            label: None,
            super_chat: None,
            emotes: Vec::new(),
            avatar: None,
        })
    };
    bot.update(cx, |b, cx| b.open_raffle(cx));
    chat.update(cx, |c, cx| c.push_history([message("viejo", "!participar")], cx));
    bot.read_with(cx, |b, _| assert_eq!(b.brain.raffle.len(), 0, "los de antes de conectarse no cuentan"));
    chat.update(cx, |c, cx| c.push_batch([message("a", "!participar"), message("b", "entra en malo.com")], cx));
    bot.read_with(cx, |b, _| assert_eq!(b.brain.raffle.len(), 1));
    chat.read_with(cx, |c, _| {
        let deleted: Vec<&str> =
            c.lines().iter().filter(|l| l.deleted).filter_map(|l| if let Line::Message(m) = &l.line { Some(&*m.id) } else { None }).collect();
        assert_eq!(deleted, ["b"]);
    });
    bot.update(cx, |b, cx| b.close_raffle(cx));
    bot.read_with(cx, |b, _| assert_eq!((b.brain.raffle.open, b.brain.raffle.len()), (false, 1)));
    bot.update(cx, |b, cx| b.cancel_raffle(cx));
    bot.read_with(cx, |b, _| assert_eq!(b.brain.raffle.len(), 0));
    main.update(cx, |m, _| m.engine.shutdown());
}

/// Las órdenes de fuera (la red se prueba en `control`).
#[gpui_kit::test]
fn orders_from_other_programs_are_carried_out(cx: &mut TestAppContext) {
    use crate::control::Order;
    let (handle, main) = open(cx);
    let first = main.update(cx, |m, cx| {
        let first = m.config.active_scene;
        m.add_scene(cx);
        m.config.scenes[0].name = "Sólo cámara".into();
        m.config.control.port = 0;
        m.set_control(true, cx);
        assert_eq!((m.control_error.clone(), m.config.control.key.len()), (None, 32));
        first
    });
    let mut run = |order: Order| {
        cx.update_window(handle, |_, window, cx| main.update(cx, |m, cx| m.run_order(order, window, cx))).unwrap()
    };
    let answer = run(Order::Scene("sólo CÁMARA".into())).unwrap();
    assert!(answer.contains(r#""al_aire":"Sólo cámara""#) && answer.contains(r#""directo":false"#), "{answer}");
    assert_eq!(run(Order::Scene("no existe".into())), None);
    // Pedir que pare lo que no está en marcha no lo enciende.
    assert!(run(Order::Stream(false)).unwrap().contains(r#""directo":false"#));
    assert!(run(Order::Record(false)).unwrap().contains(r#""grabando":false"#));
    main.update(cx, |m, cx| {
        assert_eq!(m.config.active_scene, first);
        m.set_control(false, cx);
        m.engine.shutdown();
    });
}

/// El mando del celular: escenas al aire también en modo estudio.
#[gpui_kit::test]
fn scene_from_the_phone_changes_what_is_on_air_also_in_studio_mode(cx: &mut TestAppContext) {
    use crate::control::Order;
    let (handle, main) = open(cx);
    let second = main.update(cx, |m, cx| {
        let first = m.config.active_scene;
        m.toggle_studio(cx);
        m.add_scene(cx);
        let second = m.config.active_scene;
        m.config.scenes[1].name = "Charla".into();
        m.run_mouse_action(MouseAction::Scene(first), cx);
        assert_eq!(m.engine.scene().id, first);
        second
    });
    let mut run = |order: Order| {
        cx.update_window(handle, |_, window, cx| main.update(cx, |m, cx| m.run_order(order, window, cx))).unwrap()
    };
    let answer = run(Order::SceneOnAir("charla".into())).unwrap();
    assert!(answer.contains(r#""al_aire":"Charla""#), "{answer}");
    assert_eq!(run(Order::SceneOnAir("no existe".into())), None);
    main.update(cx, |m, _| {
        assert_eq!(m.engine.scene().id, second, "al aire, no sólo preparada");
        m.engine.shutdown();
    });
}

/// Empezar desde el celular: si no puede, contesta por qué.
#[gpui_kit::test]
fn starting_without_destinations_says_why(cx: &mut TestAppContext) {
    use crate::control::Order;
    let (handle, main) = open(cx);
    let mut run = |order: Order| {
        let answer = cx.update_window(handle, |_, window, cx| main.update(cx, |m, cx| m.run_order(order, window, cx))).unwrap();
        serde_json::from_str::<serde_json::Value>(&answer.unwrap()).unwrap()
    };
    let state = run(Order::GoLive);
    assert_eq!(state["directo"], false);
    assert!(state["por"].as_str().unwrap().contains("destinos"), "{state}");
    assert!(run(Order::Status).get("por").is_none(), "sólo cuando algo falla");
    // Silenciar el celular y «Ya vuelvo» se ven en el estado.
    assert_eq!(run(Order::PhoneMute)["celular_mudo"], true);
    assert_eq!(run(Order::PhoneMute)["celular_mudo"], false);
    assert_eq!(run(Order::BeRightBack(true))["ya_vuelvo"], true);
    assert_eq!(run(Order::BeRightBack(false))["ya_vuelvo"], false);
    main.update(cx, |m, _| m.engine.shutdown());
}

/// Modo estudio: ni cambiar de escena ni editarla sale hasta pasarla al directo.
#[gpui_kit::test]
fn studio_mode_keeps_edits_off_air(cx: &mut TestAppContext) {
    let (handle, main) = open(cx);
    main.update(cx, |m, cx| {
        let first = m.config.active_scene;
        m.toggle_studio(cx);
        m.add_scene(cx);
        let second = m.config.active_scene;
        assert_eq!(m.engine.scene().id, first, "cambiar de escena no la saca");
        let id = m.add_source("Color".into(), SourceKind::Color { rgb: 0xFF }, cx);
        m.run_mouse_action(MouseAction::GoOnAir, cx);
        assert_eq!((m.engine.scene().id, m.engine.scene().sources.len()), (second, 1));
        m.source_mut(id).unwrap().visible = false;
        m.scene_changed(cx);
        assert!(m.engine.scene().sources[0].visible, "ni editar la que está al aire");
    });
    frame_of(handle, cx);
    main.update(cx, |m, cx| {
        let on_air = m.engine.scene().id;
        m.step_scene(1, cx);
        assert_ne!(m.config.active_scene, on_air);
        m.toggle_studio(cx);
        assert_eq!((m.config.active_scene, m.engine.scene().id), (on_air, on_air), "al salir sigue la misma al aire");
        assert!(!m.engine.scene().sources[0].visible, "y ya con lo editado");
        m.engine.shutdown();
    });
}

fn frame_of(handle: gpui_kit::AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
}

#[gpui_kit::test]
fn programs_get_their_own_volume(cx: &mut TestAppContext) {
    let (handle, main) = open(cx);
    main.update(cx, |m, cx| {
        m.set_app_volume("Discord.exe", Some(1.0), cx);
        m.set_app_volume("discord.exe", Some(0.3), cx);
        m.config.toggle_music_app("Spotify.exe");
        // Twitch: sólo en directo de fábrica; «Siempre» y «Nunca» se guardan.
        let before = std::mem::replace(&mut m.config.destinations, vec![crate::config::Destination::new(crate::config::Platform::Twitch)]);
        let id = m.config.destinations[0].id;
        let mode = |m: &crate::ui::main_view::MainView| (m.config.destinations[0].no_music, m.config.destinations[0].vod_music);
        assert_eq!(mode(m), (false, false));
        m.set_twitch_music(id, (false, true), cx);
        assert_eq!(mode(m), (false, true));
        m.set_twitch_music(id, (true, true), cx);
        assert_eq!(mode(m), (true, false), "«Nunca» no deja «Siempre» guardado");
        m.set_twitch_music(id, (false, false), cx);
        assert_eq!(mode(m), (false, false));
        m.config.destinations = before;
        assert_eq!(m.config.audio.app_volumes.len(), 1);
        assert_eq!(m.config.audio.app_volumes[0].volume, 0.3);
        assert_eq!(m.config.audio.apart(), ["Spotify.exe", "Discord.exe"]);
        m.toggle_app_mute("Discord.exe", cx);
        assert!(m.config.audio.app_volumes[0].muted);
    });
    // En el mezclador, con su fila y el botón para agregar otro.
    frame_of(handle, cx);
    let mut cx = VisualTestContext::from_window(handle, cx);
    assert!(cx.debug_bounds("mixer-add").is_some() && cx.debug_bounds("mixer-app-0").is_some());
    main.update(&mut cx, |m, cx| m.set_app_volume("Discord.exe", None, cx));
    cx.update(|window, cx| frame(window, cx));
    assert!(cx.debug_bounds("mixer-app-0").is_none());
    main.update(&mut cx, |m, _| {
        assert!(m.config.audio.app_volumes.is_empty());
        m.engine.shutdown();
    });
}

#[gpui_kit::test]
fn mouse_buttons_are_learned_and_run_their_action(cx: &mut TestAppContext) {
    let (_, main) = open(cx);
    main.update(cx, |m, cx| {
        let first = m.config.active_scene;
        // Sin asignar, un botón no hace nada.
        m.mouse_button_pressed(4, cx);
        assert!(m.config.mouse_buttons.is_empty());

        m.learn_mouse_button(true, cx);
        m.mouse_button_pressed(4, cx);
        assert!(!m.mouse_learning, "se asigna el primer botón que se pulsa");
        assert_eq!(m.config.mouse_buttons, vec![MouseBinding { button: 4, action: MouseAction::NextScene }]);
        assert_eq!(m.config.active_scene, first, "asignarlo no lo ejecuta");

        m.mouse_button_pressed(4, cx);
        assert_eq!(m.config.active_scene, first, "con una sola escena no cambia");
        m.add_scene(cx);
        let second = m.config.active_scene;
        m.add_scene(cx);
        let third = m.config.active_scene;
        m.mouse_button_pressed(4, cx);
        assert_eq!(m.config.active_scene, first, "de la última vuelve a la primera");

        m.set_mouse_action(4, MouseAction::PreviousScene, cx);
        m.mouse_button_pressed(4, cx);
        assert_eq!(m.config.active_scene, third, "de la primera va a la última");

        m.set_mouse_action(4, MouseAction::LastScene, cx);
        m.run_mouse_action(MouseAction::Scene(second), cx);
        m.mouse_button_pressed(4, cx);
        assert_eq!(m.config.active_scene, third, "vuelve a la de antes");
        m.mouse_button_pressed(4, cx);
        assert_eq!(m.config.active_scene, second, "y otra vez alterna");

        let muted = m.config.audio.mic_muted;
        m.set_mouse_action(4, MouseAction::ToggleMic, cx);
        m.mouse_button_pressed(4, cx);
        assert_eq!(m.config.audio.mic_muted, !muted);

        // Un botón ya asignado no se duplica al volver a asignarlo.
        m.learn_mouse_button(true, cx);
        m.mouse_button_pressed(4, cx);
        assert_eq!(m.config.mouse_buttons.len(), 1);
        assert_eq!(m.config.audio.mic_muted, !muted, "mientras se asigna, no ejecuta su acción");

        m.remove_mouse_button(4, cx);
        assert!(m.config.mouse_buttons.is_empty());
    });
}

#[gpui_kit::test]
fn sources_reorder_by_dragging_them_in_the_list(cx: &mut TestAppContext) {
    let (handle, main) = open(cx);
    let ids = main.update(cx, |m, cx| {
        ["Fondo", "Cámara", "Título"].map(|name| m.add_source(name.into(), SourceKind::Color { rgb: 0 }, cx))
    });
    let order = |main: &gpui_kit::Entity<crate::ui::main_view::MainView>, cx: &mut gpui_kit::VisualTestContext| {
        main.read_with(cx, |m, _| m.config.active_scene().sources.iter().map(|s| s.id).collect::<Vec<_>>())
    };
    let mut cx = gpui_kit::VisualTestContext::from_window(handle, cx);
    let drag = |cx: &mut gpui_kit::VisualTestContext, from: usize, to: usize| {
        cx.update(frame);
        let row = |cx: &mut gpui_kit::VisualTestContext, ix: usize| {
            cx.debug_bounds(format!("source-row-{ix}").leak()).expect("fila de la fuente").center()
        };
        let (start, end) = (row(cx, from), row(cx, to));
        let none = gpui_kit::Modifiers::none();
        cx.simulate_mouse_down(start, gpui_kit::MouseButton::Left, none);
        for step in 1..=4 {
            let t = step as f32 / 4.;
            let at = gpui_kit::point(start.x, start.y + (end.y - start.y) * t);
            cx.simulate_mouse_move(at, gpui_kit::MouseButton::Left, none);
        }
        cx.simulate_mouse_up(end, gpui_kit::MouseButton::Left, none);
    };
    let [fondo, camara, titulo] = ids;
    // La lista muestra delante lo último: «Título», «Cámara», «Fondo».
    drag(&mut cx, 2, 0);
    assert_eq!(order(&main, &mut cx), [camara, titulo, fondo], "«Fondo» sube y queda delante");
    drag(&mut cx, 0, 1);
    assert_eq!(order(&main, &mut cx), [camara, fondo, titulo], "y baja un puesto");
    main.update(&mut cx, |m, cx| {
        assert_eq!(m.selected, Some(fondo), "queda elegida la que se arrastra");
        m.undo(cx);
        assert_eq!(m.config.active_scene().sources.iter().map(|s| s.id).collect::<Vec<_>>(), [camara, titulo, fondo]);
        m.engine.shutdown();
    });
}

/// Una donación de la página propia llega a Actividad, pasa por las palabras
/// prohibidas y no se vuelve a anunciar al reabrir.
#[gpui_kit::test]
fn donations_reach_the_activity_once(cx: &mut TestAppContext) {
    use crate::donations::Event;
    use crate::tips::Tip;
    let (_, main) = open(cx);
    let code = format!("https://don.example#{}", "a".repeat(48));
    let donations = main.update(cx, |m, cx| {
        m.config.bot.blocked_words = "feo".into();
        m.config.donations.code = code.clone();
        let (page, donations) = (m.config.donations.clone(), m.donations.clone());
        donations.update(cx, |d, cx| d.follow(&page, cx));
        donations
    });
    assert!(donations.read_with(cx, |d, _| d.is_set()));
    for (n, message) in [(4, "¡Vamos!"), (5, "qué feo")] {
        let tip = Tip { id: n.to_string(), name: "Ana".into(), amount: "1500 ARS".into(), message: message.into() };
        donations.update(cx, |d, cx| d.on_event(Event::Tip(tip, n), cx));
    }
    main.update(cx, |m, cx| {
        assert_eq!((m.config.donations.seen, m.config.donations.url()), (Some(5), Some("https://don.example".into())));
        assert_eq!(m.values.get("ultima_donacion"), Some("Ana".into()));
        // A medio escribir, se desconecta.
        m.config.donations.code.truncate(30);
        let page = m.config.donations.clone();
        m.donations.update(cx, |d, cx| {
            d.follow(&page, cx);
            assert!(!d.is_set());
        });
        m.engine.shutdown();
    });
}

/// Un directo queda en el historial, con su resumen a la vista; una prueba o uno muy corto, no.
#[gpui_kit::test]
fn a_stream_is_remembered_and_summed_up(cx: &mut TestAppContext) {
    use super::super::activity::Entry;
    use super::super::chat::{Badge, Line, Message};
    // El hilo puede haber hecho antes otra prueba con el mismo perfil.
    test_config();
    let _ = std::fs::remove_file(crate::streams::path());
    let (handle, main) = open(cx);
    let (streams, chat, activity) = main.update(cx, |m, _| {
        m.window = Some(handle);
        (m.streams.clone(), m.chat.clone(), m.activity.clone())
    });
    let message = |author: &str, badges: Vec<Badge>| {
        Line::Message(Message {
            platform: Platform::Kick,
            id: author.into(),
            author: author.into(),
            name: author.into(),
            color: None,
            text: "hola".into(),
            action: false,
            badges,
            label: None,
            super_chat: None,
            emotes: Vec::new(),
            avatar: None,
        })
    };
    let saved = || crate::streams::load(&crate::streams::path()).unwrap();
    streams.update(cx, |s, cx| s.test_follow(Some(1), false, &[("Kick", Some(3))], cx));
    chat.update(cx, |c, cx| c.push_batch([message("ana", vec![]), message("canal", vec![Badge::Owner])], cx));
    activity.update(cx, |a, cx| a.push([Entry { count: 4, ..Entry::follow(Platform::Kick, String::new()) }], cx));
    // Cada persona una vez; ni el canal ni los bots.
    streams.update(cx, |s, _| {
        s.present(vec!["ana".into(), "canal".into(), "nightbot".into()], "Canal");
        s.present(vec!["ana".into(), "luis".into()], "Canal");
    });
    streams.update(cx, |s, cx| s.test_follow(Some(61), false, &[("Kick", Some(9))], cx));
    // Veinte segundos de bitrate, con la imagen quieta en la mitad.
    let dest = crate::engine::DestStats {
        id: 7, state: Some(crate::engine::DestState::Live), kbps: 8000, target_kbps: 8160, qp: Some(24.), ..Default::default()
    };
    let mut stats = crate::engine::Stats { streaming: true, render_fps: 60., dests: vec![dest], ..Default::default() };
    let names = std::collections::HashMap::from([(7, "Twitch".to_string())]);
    // Al quinto segundo se pierden tres por la conexión y uno por el PC.
    (stats.dests[0].total_frames, stats.frames_lagged) = (60, 0);
    for second in 0..25 {
        if second == 5 {
            (stats.dests[0].dropped_frames, stats.dests[0].late_frames, stats.dests[0].total_frames) = (4, 1, 1500);
        }
        (stats.dests[0].kbps, stats.dests[0].qp) = if second < 15 { (8000, Some(24.)) } else { (5000, Some(10.)) };
        streams.update(cx, |s, cx| s.test_watch(&stats, &names, cx));
    }
    assert_eq!(saved()[0].secs, 61, "se guarda también en marcha");
    // Parar y seguir con otro sin que pase un segundo entre medias.
    streams.update(cx, |s, cx| s.test_follow(Some(0), false, &[], cx));
    streams.update(cx, |s, cx| s.test_follow(None, false, &[], cx));
    streams.update(cx, |s, cx| s.test_follow(Some(90), true, &[], cx));
    streams.update(cx, |s, cx| s.test_follow(None, true, &[], cx));
    cx.run_until_parked();
    let all = streams.read_with(cx, |s, _| s.all().to_vec());
    assert_eq!(saved(), all);
    assert_eq!(all.len(), 1, "ni el de 0 segundos ni la prueba");
    let bitrate = &all[0].bitrate["Twitch"];
    assert_eq!(all[0].frames["Twitch"], (4, 1500));
    assert_eq!(all[0].losses.iter().map(|l| (l.frames, l.pc)).collect::<Vec<_>>(), [(1, true), (3, false)]);
    assert_eq!((bitrate.secs, bitrate.average(), bitrate.low, bitrate.calm, bitrate.problem()), (20, 6500, 5000, 10, None));
    assert_eq!((all[0].messages, all[0].people, all[0].followers, all[0].peak), (1, 1, 4, 9));
    assert_eq!(all[0].visitors["Twitch"], 2);
    let kick = &all[0].shares["Kick"];
    assert_eq!((kick.messages, kick.people, kick.followers), (1, 1, 4));
    cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();
    let mut cx = VisualTestContext::from_window(handle, cx);
    assert!(cx.debug_bounds("stream-summary").is_some(), "el resumen sale solo");
    assert!(cx.debug_bounds("stream-bitrate").is_some());
    assert!(cx.debug_bounds("stream-losses").is_some());
    // Sin memoria en el PC, se ve abajo hasta que se recupera.
    for (free, seen) in [(1u64 << 29, true), (1 << 34, false)] {
        main.update(&mut cx, |m, cx| (0..5).for_each(|_| m.test_memory((free, 1 << 35), cx)));
        cx.run_until_parked();
        cx.update(|window, cx| frame(window, cx));
        assert_eq!(cx.debug_bounds("low-memory").is_some(), seen);
    }
    assert!(cx.debug_bounds("stream-platforms").is_some());
    // Las vistas de Kick llegan después y se guardan.
    streams.update(&mut cx, |s, cx| s.test_add_views(all[0].started, 20, cx));
    assert_eq!(saved()[0].views["Kick"], 20);
    // Una meta con el total del canal va al día, y sólo con lo conectado.
    main.update(&mut cx, |m, cx| {
        use crate::config::{GoalKind, GoalStyle, Platform, Source, SourceKind};
        let goal = Source::new("Meta", SourceKind::Goal(GoalStyle { counts: GoalKind::Total, per_stream: false, ..Default::default() }), (1920, 1080));
        m.config.active_scene_mut().sources.push(goal);
        m.config.kick_channel = "canal".into();
        m.set_follower_total(Platform::Kick, 120, cx);
        m.set_follower_total(Platform::Twitch, 900, cx);
        assert_eq!((m.config.followers_on(None), m.config.followers_on(Some(Platform::Twitch))), (120, 0));
        assert_eq!(m.config.follower_counts(), [(Platform::Kick, Some(120))], "al elegir la meta, sólo lo conectado");
        m.set_follower_total(Platform::Kick, 119, cx);
        assert_eq!(m.config.followers_on(Some(Platform::Kick)), 119, "también baja");
        m.add_to_goals(&[Entry::follow(Platform::Kick, "ana".into())], cx);
        let Some(SourceKind::Goal(style)) = m.config.active_scene().sources.last().map(|s| &s.kind) else { panic!() };
        assert_eq!(style.reached, 0.0, "no se cuenta dos veces");
    });
    main.update(&mut cx, |m, _| m.engine.shutdown());
}
