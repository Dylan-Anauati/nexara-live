//! Ajustes → General → Copia de seguridad: guardar y restaurar todo en un
//! archivo, y traer lo de OBS Studio.

use super::main_view::MainView;
use super::settings::{group, row};
use crate::backup;
use crate::config::Config;
use crate::i18n::{is_english, tr};
use crate::obs_import;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::rc::Rc;

pub fn settings_group(main: &Entity<MainView>, cx: &App) -> Div {
    let act = |id: &'static str, label: &'static str, f: fn(&Entity<MainView>, &mut Window, &mut App)| {
        let main = main.clone();
        div()
            .debug_selector(move || id.into())
            .child(Button::new(id).outline().small().label(label).on_click(move |_, window, cx| f(&main, window, cx)))
    };
    group(
        tr("Copia de seguridad", "Backup"),
        [
            row(
                tr("Guardar todo en un archivo", "Save everything to a file"),
                Some(tr(
                    "Escenas, imágenes, alertas, transiciones, bot, puntos e historial. Tus claves y cuentas no van dentro. Las páginas web de tus escenas sí, con su dirección: no compartas el archivo.",
                    "Scenes, images, alerts, transitions, bot, points and history. Your keys and accounts aren't included. The web pages in your scenes are, with their address: don't share the file.",
                )),
                h_flex()
                    .gap_2()
                    .child(act("backup-save", tr("Guardar copia", "Save backup"), save))
                    .child(act("backup-restore", tr("Restaurar…", "Restore…"), restore)),
                cx,
            ),
            row(
                tr("Traer lo de OBS Studio", "Bring your OBS Studio setup"),
                Some(tr(
                    "Las escenas, las fuentes y los destinos del perfil que uses en OBS. OBS no se toca.",
                    "The scenes, sources and destinations of the profile you use in OBS. OBS isn't changed.",
                )),
                act("obs-import", tr("Importar de OBS", "Import from OBS"), import_obs),
                cx,
            ),
        ],
        cx,
    )
}

fn warn(title: &'static str, error: impl std::fmt::Display, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::warning(format!("{error}")).title(title), cx);
}

/// Cambiar el perfil cierra la app: en directo o grabando, no.
fn busy(main: &Entity<MainView>, window: &mut Window, cx: &mut App) -> bool {
    let engine = &main.read(cx).engine;
    let busy = engine.is_streaming() || engine.is_recording();
    if busy {
        let text = tr("Termina antes el directo o la grabación.", "End the stream or the recording first.");
        window.push_notification(Notification::warning(text), cx);
    }
    busy
}

fn save(main: &Entity<MainView>, window: &mut Window, cx: &mut App) {
    let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
    let name = chrono::Local::now().format("NEXARA LIVE %Y-%m-%d").to_string();
    let path = cx.prompt_for_new_path(&dir, Some(&format!("{name}.{}", backup::EXTENSION)));
    let config = main.read(cx).config.clone();
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(mut path))) = path.await else { return };
            if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case(backup::EXTENSION)) {
                let mut name = path.file_name().unwrap_or_default().to_os_string();
                name.push(format!(".{}", backup::EXTENSION));
                path.set_file_name(name);
            }
            let to = path.clone();
            let saved = cx.background_spawn(async move { backup::save(&config, &to) }).await;
            cx.update(|window, cx| match saved {
                Ok(()) => {
                    cx.reveal_path(&path);
                    window.push_notification(
                        Notification::success(tr(
                            "Copia guardada. Llévala a otro equipo o guárdala en la nube.",
                            "Backup saved. Take it to another PC or keep it in the cloud.",
                        )),
                        cx,
                    );
                }
                Err(e) => warn(tr("No se pudo guardar la copia", "Couldn't save the backup"), format!("{e:#}"), window, cx),
            })
            .ok();
        })
        .detach();
}

fn restore(main: &Entity<MainView>, window: &mut Window, cx: &mut App) {
    if busy(main, window, cx) {
        return;
    }
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(tr("Restaurar", "Restore").into()),
    });
    let (main, here) = (main.clone(), main.read(cx).config.clone());
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let ready = cx.background_spawn(async move { backup::prepare(&path, &here) }).await;
            cx.update(|window, cx| match ready {
                Ok(summary) => confirm_restore(&main, summary, window, cx),
                Err(e) => warn(tr("No se pudo leer la copia", "Couldn't read the backup"), format!("{e:#}"), window, cx),
            })
            .ok();
        })
        .detach();
}

/// Lo que pasa al aceptar, igual en los dos diálogos.
fn consequences() -> Div {
    div().text_xs().child(tr(
        "NEXARA LIVE se cerrará y volverá a abrirse sola. Lo que tienes ahora queda guardado en su carpeta, y las cuentas y claves de este equipo siguen.",
        "NEXARA LIVE will close and reopen on its own. What you have now is kept in its folder, and this PC's accounts and keys stay.",
    ))
}

pub(super) fn confirm_restore(main: &Entity<MainView>, summary: backup::Summary, window: &mut Window, cx: &mut App) {
    let when = chrono::DateTime::from_timestamp(summary.created, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string())
        .unwrap_or_default();
    let scenes = summary.scenes.join(", ");
    let accept: Rc<dyn Fn(&mut Window, &mut App)> = {
        let main = main.clone();
        Rc::new(move |window, cx| finish(&main, window, cx))
    };
    window.open_dialog(cx, move |dialog, _, cx| {
        let muted = cx.theme().muted_foreground;
        dialog
            .w(px(460.))
            .title(tr("Restaurar esta copia", "Restore this backup"))
            .child(
                v_flex()
                    .gap_2()
                    .text_sm()
                    .child(trf!("Es del {when} y trae {} archivos.", "From {when}, with {} files.", summary.files))
                    .child(trf!("Escenas: {scenes}", "Scenes: {scenes}"))
                    .child(consequences().text_color(muted)),
            )
            .footer(footer(tr("Restaurar y reabrir", "Restore and reopen"), accept.clone()))
    });
}

/// Cancelar no tiene que deshacer nada: lo preparado sin confirmar se borra solo.
fn footer(label: &'static str, accept: Rc<dyn Fn(&mut Window, &mut App)>) -> DialogFooter {
    DialogFooter::new()
        .child(
            Button::new("restore-cancel")
                .outline()
                .label(tr("Cancelar", "Cancel"))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(
            div()
                .debug_selector(|| "restore-accept".into())
                .child(Button::new("restore-accept").primary().label(label).on_click(move |_, window, cx| accept(window, cx))),
        )
}

/// Deja lo preparado listo para la próxima vez, y reabre la app.
fn finish(main: &Entity<MainView>, window: &mut Window, cx: &mut App) {
    // Pudo empezar a grabar con el diálogo abierto.
    if busy(main, window, cx) {
        return;
    }
    let done = backup::confirm().and_then(|()| backup::reopen_when_closed());
    match done {
        Ok(()) => cx.defer(|cx| cx.dispatch_action(&super::Quit)),
        Err(e) => {
            backup::cancel();
            window.close_dialog(cx);
            warn(tr("No se pudo cambiar", "Couldn't switch"), format!("{e:#}"), window, cx);
        }
    }
}

pub(super) fn import_obs(main: &Entity<MainView>, window: &mut Window, cx: &mut App) {
    if busy(main, window, cx) {
        return;
    }
    let (main, here) = (main.clone(), main.read(cx).config.clone());
    window
        .spawn(cx, async move |cx| {
            let base = here.clone();
            let found = cx
                .background_spawn(async move { obs_import::import(&obs_import::default_dir(), &base, &obs_import::System) })
                .await;
            cx.update(|window, cx| match found {
                Ok(found) => confirm_import(&main, here, found, window, cx),
                Err(e) => {
                    log::warn!("Importar de OBS: {e:#}");
                    let text = tr(
                        "No se encontró OBS Studio con escenas en este equipo.",
                        "No OBS Studio with scenes was found on this PC.",
                    );
                    warn(tr("No hay nada que importar", "Nothing to import"), text, window, cx)
                }
            })
            .ok();
        })
        .detach();
}

struct ImportDialog {
    main: Entity<MainView>,
    here: Config,
    found: obs_import::Import,
    /// Añadirlas a las de aquí, en vez de ponerlas en su lugar.
    keep: bool,
}

pub(super) fn confirm_import(main: &Entity<MainView>, here: Config, found: obs_import::Import, window: &mut Window, cx: &mut App) {
    // Recién instalada no hay nada que conservar.
    let keep = here.scenes.iter().any(|s| !s.sources.is_empty());
    let view = cx.new(|_| ImportDialog { main: main.clone(), here, found, keep });
    let accept: Rc<dyn Fn(&mut Window, &mut App)> = {
        let view = view.clone();
        Rc::new(move |window, cx| {
            let (main, config) = {
                let v = view.read(cx);
                (v.main.clone(), if v.keep { backup::add_scenes(&v.here, &v.found.config) } else { v.found.config.clone() })
            };
            match backup::prepare_config(&config) {
                Ok(()) => finish(&main, window, cx),
                Err(e) => warn(tr("No se pudo importar", "Couldn't import"), format!("{e:#}"), window, cx),
            }
        })
    };
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(px(520.))
            .title(tr("Importar de OBS Studio", "Import from OBS Studio"))
            .child(view.clone())
            .footer(footer(tr("Importar y reabrir", "Import and reopen"), accept.clone()))
    });
}

impl Render for ImportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let scenes: Vec<&str> = self.found.config.scenes.iter().map(|s| s.name.as_str()).collect();
        let sources: usize = self.found.config.scenes.iter().map(|s| s.sources.len()).sum();
        let notes = &self.found.notes;
        v_flex()
            .gap_3()
            .text_sm()
            .child(trf!(
                "Escenas: {} · Fuentes: {sources} · {}",
                "Scenes: {} · Sources: {sources} · {}",
                scenes.len(),
                scenes.join(", ")
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Switch::new("obs-keep")
                            .small()
                            .label(tr("Conservar mis escenas de ahora", "Keep my current scenes"))
                            .checked(self.keep)
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                this.keep = *on;
                                cx.notify();
                            })),
                    )
                    .child(div().text_xs().text_color(muted).child(if self.keep {
                        tr(
                            "Las de OBS se añaden detrás. Tu calidad y tu lienzo no cambian.",
                            "OBS's are added after them. Your quality and canvas don't change.",
                        )
                    } else {
                        tr(
                            "Las de OBS ocupan su lugar, con su resolución, su calidad y su audio.",
                            "OBS's take their place, with its resolution, quality and audio.",
                        )
                    })),
            )
            .when(!notes.is_empty(), |el| {
                el.child(
                    v_flex()
                        .gap_1()
                        .child(trf!("Lo que no pasa igual ({}):", "What doesn't carry over as is ({}):", notes.len()))
                        .child(
                            v_flex()
                                .max_h(px(180.))
                                .overflow_y_scrollbar()
                                .text_xs()
                                .text_color(muted)
                                .gap_1()
                                .when(is_english(), |el| el.child("(In Spanish only)"))
                                .children(notes.iter().map(|note| div().child(format!("· {note}")))),
                        ),
                )
            })
            .child(consequences().text_color(muted))
    }
}
