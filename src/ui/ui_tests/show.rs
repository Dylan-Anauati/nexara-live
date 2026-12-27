//! Sonidos del chat, marcas, raids, animaciones y celular, con la app entera.

use super::{frame, open, open_shell, test_config};
use crate::config::{ChatSound, Config, MouseAction, Platform, Scene, SourceKind};
use crate::control::Order;
use crate::ui::activity::{Entry, Kind};
use crate::ui::chat::{Badge, Incoming, Message};
use crate::ui::main_view::MainView;
use crate::ui::{dialogs, settings};
use crate::widgets::{WidgetKind, WidgetStyle};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};

fn message(name: &str, text: &str, badges: Vec<Badge>) -> Message {
    Message {
        platform: Platform::Twitch,
        id: String::new(),
        author: name.to_lowercase(),
        name: name.into(),
        color: None,
        text: text.into(),
        action: false,
        badges,
        label: None,
        super_chat: None,
        emotes: Vec::new(),
        avatar: None,
    }
}

fn live_config() -> Config {
    let mut config = test_config();
    config.output.record_dir = Config::path().parent().unwrap().to_string_lossy().into_owned();
    let dest = config.destinations.iter_mut().find(|d| d.platform == Platform::Instagram).unwrap();
    (dest.server, dest.key, dest.enabled) = ("rtmp://127.0.0.1:9/live".into(), "test".into(), true);
    config
}

fn say(cx: &mut TestAppContext, main: &Entity<MainView>, messages: Vec<Message>) {
    let chat = main.read_with(cx, |m, _| m.chat.clone());
    cx.update(|cx| chat.update(cx, |_, cx| cx.emit(Incoming(messages))));
    cx.run_until_parked();
}

fn tick(cx: &mut TestAppContext, main: &Entity<MainView>) {
    let show = main.read_with(cx, |m, _| m.show.clone());
    cx.update(|cx| show.update(cx, |s, cx| s.test_tick(cx)));
    cx.run_until_parked();
}

/// Lo que enseña la animación de ese tipo en la escena activa.
fn shown(cx: &TestAppContext, main: &Entity<MainView>, kind: WidgetKind) -> crate::widgets::Live {
    main.read_with(cx, |m, _| m.test_widget(kind).expect("está en la escena"))
}

#[gpui_kit::test]
fn a_raid_changes_the_scene_and_goes_back(cx: &mut TestAppContext) {
    let mut config = live_config();
    let home = config.active_scene;
    let (welcome, other) = (Scene::new("Bienvenida"), Scene::new("Otra"));
    let (raid, third) = (welcome.id, other.id);
    config.scenes.extend([welcome, other]);
    config.show.raid.scene = Some(raid);
    config.show.raid.min = 5;
    let (_, shell) = open_shell(cx, config);
    let main = shell.read_with(cx, |s, _| s.main().clone());
    let scene = |cx: &TestAppContext| main.read_with(cx, |m, _| m.config.active_scene);
    let arrive = |cx: &mut TestAppContext, viewers: u32| {
        let activity = main.read_with(cx, |m, _| m.activity.clone());
        let entry = Entry {
            platform: Platform::Twitch,
            kind: Kind::Raid,
            who: "Ana".into(),
            what: format!("Raid con {viewers} espectadores"),
            note: String::new(),
            count: 1,
            money: None,
        };
        cx.update(|cx| activity.update(cx, |_, cx| cx.emit(vec![entry])));
        cx.run_until_parked();
    };
    let over = |cx: &mut TestAppContext| {
        let show = main.read_with(cx, |m, _| m.show.clone());
        cx.update(|cx| show.update(cx, |s, _| s.expire_welcome()));
        tick(cx, &main);
    };
    arrive(cx, 30);
    assert_eq!(scene(cx), home, "sin emitir no cambia nada");
    main.update(cx, |m, _| m.engine.start_stream(&m.config).unwrap());
    arrive(cx, 4);
    assert_eq!(scene(cx), home, "no llega al mínimo");
    arrive(cx, 30);
    assert_eq!(scene(cx), raid);
    tick(cx, &main);
    assert_eq!(scene(cx), raid, "todavía no es la hora");
    arrive(cx, 8);
    over(cx);
    assert_eq!(scene(cx), home, "dos raids seguidas vuelven a la de antes, no a la de bienvenida");

    arrive(cx, 30);
    cx.update(|cx| main.update(cx, |m, cx| m.run_mouse_action(MouseAction::Scene(third), cx)));
    over(cx);
    assert_eq!(scene(cx), third, "si se cambia a mano, no se toca");
    main.update(cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn the_chat_marks_spins_and_hits_the_boss(cx: &mut TestAppContext) {
    let mut config = live_config();
    config.show.sounds = vec![ChatSound { id: 7, name: "susto".into(), cost: 50, ..ChatSound::default() }];
    config.show.boss_chat = true;
    let (handle, shell) = open_shell(cx, config);
    let main = shell.read_with(cx, |s, _| s.main().clone());
    for kind in [WidgetKind::Wheel, WidgetKind::Boss, WidgetKind::Leaders] {
        cx.update_window(handle, |_, window, cx| {
            main.update(cx, |m, cx| dialogs::add_source(m, dialogs::NewSource::Widget(kind), window, cx));
            window.close_dialog(cx);
        })
        .unwrap();
    }
    let video = main.update(cx, |m, _| {
        m.engine.start_stream(&m.config).unwrap();
        m.engine.start_record(&m.config).unwrap()
    });
    tick(cx, &main);
    let marks = std::path::Path::new(&video).with_file_name(format!(
        "{} marcas.txt",
        std::path::Path::new(&video).file_stem().unwrap().to_string_lossy()
    ));
    let life = main.read_with(cx, |m, _| m.config.show.boss.life);
    let still = shown(cx, &main, WidgetKind::Wheel);
    say(cx, &main, vec![message("Ana", "!marca nada", vec![]), message("Ana", "!ruleta", vec![]), message("Nightbot", "hola", vec![])]);
    assert!(!marks.exists(), "sólo los moderadores");
    assert!(shown(cx, &main, WidgetKind::Wheel) == still);
    assert_eq!(main.read_with(cx, |m, _| m.config.show.boss.life), life - 2, "los bots no pegan");
    tick(cx, &main);
    let rows = format!("{:?}", shown(cx, &main, WidgetKind::Leaders));
    assert!(rows.contains("Ana") && !rows.contains("Nightbot"), "{rows}");

    say(cx, &main, vec![message("Leo", "!marca  Ace en   Oregón", vec![Badge::Moderator]), message("Leo", "!ruleta", vec![Badge::Moderator])]);
    let list = std::fs::read_to_string(&marks).expect("junto al vídeo");
    assert!(list.contains("Ace en Oregón"), "{list}");
    assert!(shown(cx, &main, WidgetKind::Wheel) != still, "gira");
    cx.update_window(handle, |_, window, cx| frame(window, cx)).unwrap();

    // El celular: lo mismo que los botones, y nada que no se pueda hacer.
    let order = |cx: &mut TestAppContext, order: Order| {
        let reply = cx.update_window(handle, |_, window, cx| main.update(cx, |m, cx| m.run_order(order, window, cx))).unwrap();
        cx.run_until_parked();
        reply
    };
    let state: serde_json::Value = serde_json::from_str(&order(cx, Order::Status).unwrap()).unwrap();
    assert_eq!((&state["directo"], &state["ruleta"], &state["efectos"][0]), (&true.into(), &true.into(), &"susto".into()));
    assert!(order(cx, Order::Marker).is_some());
    assert!(std::fs::read_to_string(&marks).unwrap().lines().count() > list.lines().count());
    assert!(order(cx, Order::Effect("Susto".into())).is_some());
    assert!(order(cx, Order::Effect("otro".into())).is_none());
    main.update(cx, |m, _| {
        m.engine.stop_stream();
        m.engine.shutdown()
    });
    assert!(main.read_with(cx, |m, _| !m.engine.is_streaming()));
    let _ = (std::fs::remove_file(&video), std::fs::remove_file(&marks));
}

#[gpui_kit::test]
fn every_animation_can_be_edited(cx: &mut TestAppContext) {
    let (handle, main) = open(cx);
    for kind in WidgetKind::ALL {
        cx.update_window(handle, |_, window, cx| {
            main.update(cx, |m, cx| dialogs::add_source(m, dialogs::NewSource::Widget(kind), window, cx));
            frame(window, cx);
            let id = main.read(cx).selected.expect("queda seleccionada");
            main.read_with(cx, |m, _| match &m.source(id).unwrap().kind {
                SourceKind::Widget(style) => {
                    let fresh = WidgetStyle { live: style.live.clone(), ..WidgetStyle::new(kind) };
                    assert_eq!(*style, fresh, "abrir el editor no cambia nada");
                }
                other => panic!("{other:?}"),
            });
            window.close_dialog(cx);
            frame(window, cx);
        })
        .unwrap();
    }
    main.update(cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn viewers_and_goals_follow_the_platforms(cx: &mut TestAppContext) {
    use crate::config::GoalKind;
    let (handle, main) = open(cx);
    cx.update_window(handle, |_, window, cx| {
        main.update(cx, |m, cx| {
            dialogs::add_source(m, dialogs::NewSource::Widget(WidgetKind::Viewers), window, cx);
            m.set_viewers(Platform::Twitch, Some(7), cx);
            m.set_viewers(Platform::Kick, Some(3), cx);
            // Lo que manda el panel del directo no los borra.
            m.set_stage(Default::default(), cx);
            let rows = m.test_widget(WidgetKind::Viewers).unwrap().rows;
            assert_eq!(rows.iter().map(|r| r.value.as_str()).collect::<Vec<_>>(), ["7", "3", "10"]);
            m.stop_stream(cx);
            assert!(!m.test_widget(WidgetKind::Viewers).unwrap().on);
        });
        frame(window, cx);
        window.close_dialog(cx);
        frame(window, cx);
        main.update(cx, |m, cx| {
            m.config.follower_totals.insert("YouTube".into(), 10_700);
            m.config.youtube_exact = Some(10_743);
            m.youtube_subscribed(cx);
            dialogs::add_source(m, dialogs::NewSource::Goal, window, cx);
            let id = m.selected.unwrap();
            if let Some(SourceKind::Goal(style)) = m.source_mut(id).map(|s| &mut s.kind) {
                style.counts = GoalKind::Total;
            }
        });
        frame(window, cx);
        frame(window, cx);
        assert_eq!(main.read(cx).config.youtube_exact, Some(10_744), "abrir la meta no la toca");
    })
    .unwrap();
    let mut cx = gpui_kit::VisualTestContext::from_window(handle, cx);
    assert!(cx.debug_bounds("goal-on-2").is_some(), "se pueden quitar plataformas");
    main.update(&mut cx, |m, _| m.engine.shutdown());
}

#[gpui_kit::test]
fn the_phone_gets_a_code_and_a_new_one(cx: &mut TestAppContext) {
    let mut config = test_config();
    // Uno libre: el de siempre puede estar en uso en este equipo.
    config.phone.port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    config.show.sounds = vec![ChatSound { id: 7, name: "susto".into(), ..ChatSound::default() }];
    config.show.clips.shout = true;
    config.show.raid.scene = Some(config.active_scene);
    let (handle, shell) = open_shell(cx, config);
    let main = shell.read_with(cx, |s, _| s.main().clone());
    let key = |cx: &TestAppContext| main.read_with(cx, |m, _| (m.config.phone.key.clone(), m.phone_error.clone()));
    assert_eq!(key(cx).0, "");
    cx.update(|cx| main.update(cx, |m, cx| m.set_phone(true, cx)));
    let first = key(cx);
    assert!(first.0.len() >= 16 && first.1.is_none(), "{:?}", first.1);
    cx.update_window(handle, |_, window, cx| main.update(cx, |m, cx| settings::open_tab(m, settings::SHOW_TAB, window, cx))).unwrap();
    super::settings_window(cx, &main);
    cx.update(|cx| main.update(cx, |m, cx| m.renew_phone(cx)));
    assert!(key(cx).0 != first.0 && key(cx).1.is_none());
    main.update(cx, |m, _| m.engine.shutdown());
}
