//! 设置窗口：通用、同步、关于三个标签页。

use egui::{
    Align2, CornerRadius, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Vec2, ViewportBuilder,
    ViewportCommand, ViewportId,
};
use rustick_core::{NoteStore, MAX_FONT_SIZE, MAX_LINE_HEIGHT, MIN_FONT_SIZE, MIN_LINE_HEIGHT};
use rustick_store::SqliteStore;

use crate::app::AppAction;
use crate::i18n::tr;
use crate::manager::ManagerState;
use crate::theme::{self, palette};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    General,
    Sync,
    About,
}

pub fn show_settings_viewport(
    ctx: &egui::Context,
    store: &SqliteStore,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of("rustick-settings"),
        ViewportBuilder::default()
            .with_title(tr("Rustick 设置", "Rustick Settings"))
            .with_inner_size([460.0, 560.0])
            .with_min_inner_size([440.0, 500.0]),
        |ctx, _| {
            crate::sticky::fix_ime_commit(ctx);
            if ctx.input(|i| i.viewport().close_requested()) {
                state.settings_open = false;
            }
            if state.settings_raise {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                ctx.send_viewport_cmd(ViewportCommand::SetTheme(palette().window));
                state.settings_raise = false;
            }
            let frame = egui::Frame::new().fill(palette().bg).inner_margin(20);
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                // 居中的分段切换，各段等宽，选中时文字不会跳动。
                let tabs = [
                    (SettingsTab::General, tr("通用", "General")),
                    (SettingsTab::Sync, tr("同步", "Sync")),
                    (SettingsTab::About, tr("关于", "About")),
                ];
                let seg = Vec2::new(76.0, 26.0);
                let (row, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
                let rail = Rect::from_center_size(
                    row.center(),
                    Vec2::new(seg.x * tabs.len() as f32 + 4.0, 30.0),
                );
                ui.painter().rect_filled(rail, 8.0, palette().hover);
                for (index, (tab, label)) in tabs.into_iter().enumerate() {
                    let rect = Rect::from_min_size(
                        rail.min + Vec2::new(2.0 + seg.x * index as f32, 2.0),
                        seg,
                    );
                    let resp = ui.interact(rect, ui.id().with(label), Sense::click());
                    let selected = state.settings_tab == tab;
                    if selected {
                        ui.painter().rect(
                            rect,
                            CornerRadius::same(6),
                            palette().surface,
                            Stroke::new(1.0_f32, palette().border),
                            StrokeKind::Inside,
                        );
                    }
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        label,
                        egui::FontId::proportional(13.0),
                        if selected { palette().ink } else { palette().muted },
                    );
                    if resp.clicked() && !selected {
                        state.settings_tab = tab;
                        state.status = None;
                    }
                }
                ui.add_space(20.0);

                match state.settings_tab {
                    SettingsTab::General => show_general_tab(ui, store, state, actions),
                    SettingsTab::Sync => show_sync_tab(ui, store, state, actions),
                    SettingsTab::About => show_about_tab(ui, state),
                }
            });
        },
    );
}

fn show_general_tab(
    ui: &mut egui::Ui,
    store: &SqliteStore,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    let mut font_changed = false;
    let mut language_changed = false;
    let mut theme_changed = false;
    let mut size_done = false;
    let mut line_done = false;
    ui.spacing_mut().interact_size.y = 28.0;
    egui::Grid::new("appearance_grid")
        .num_columns(2)
        .spacing([16.0, 14.0])
        .show(ui, |ui| {
            ui.label(tr("语言", "Language"));
            let languages =
                [("", tr("跟随系统", "System")), ("zh", "中文"), ("en", "English")];
            let current = languages
                .iter()
                .find(|(id, _)| *id == state.settings.language)
                .unwrap_or(&languages[0]);
            egui::ComboBox::from_id_salt("settings-language")
                .selected_text(current.1)
                .width(260.0)
                .show_ui(ui, |ui| {
                    for (id, label) in languages {
                        language_changed |= ui
                            .selectable_value(
                                &mut state.settings.language,
                                id.to_string(),
                                label,
                            )
                            .changed();
                    }
                });
            ui.end_row();

            ui.label(tr("主题", "Theme"));
            ui.horizontal(|ui| {
                for (id, label) in
                    [("light", tr("浅色", "Light")), ("dark", tr("深色", "Dark"))]
                {
                    theme_changed |= ui
                        .selectable_value(
                            &mut state.settings.theme,
                            id.to_string(),
                            label,
                        )
                        .changed();
                }
            });
            ui.end_row();

            ui.label(tr("界面字体", "Font"));
            let default_label = tr("系统默认", "System Default");
            // rustick-app/src/theme.rs ui_fonts
            let fonts = theme::ui_fonts();
            let current = fonts
                .iter()
                .find(|font| font.id == state.settings.font_family)
                .map_or(default_label, |font| font.label());
            egui::ComboBox::from_id_salt("settings-font-family")
                .selected_text(current)
                .width(260.0)
                .height(190.0)
                .show_ui(ui, |ui| {
                    let options = fonts.iter().map(|f| (f.id.as_str(), f.label()));
                    for (id, label) in
                        std::iter::once(("", default_label)).chain(options)
                    {
                        font_changed |= ui
                            .selectable_value(
                                &mut state.settings.font_family,
                                id.to_string(),
                                label,
                            )
                            .changed();
                    }
                });
            ui.end_row();

            ui.label(tr("正文字号", "Note text size"));
            ui.spacing_mut().slider_width = 200.0;
            ui.visuals_mut().widgets.inactive.bg_fill = palette().border;
            let size = ui.add(
                egui::Slider::new(
                    &mut state.settings.font_size,
                    MIN_FONT_SIZE..=MAX_FONT_SIZE,
                )
                .step_by(1.0)
                .fixed_decimals(0)
                .trailing_fill(true),
            );
            if size.changed() {
                // rustick-app/src/theme.rs set_note_size
                theme::set_note_size(ui.ctx(), state.settings.font_size);
            }
            // 拖动过程只预览，松手后再写库。
            size_done =
                size.drag_stopped() || (size.changed() && !size.dragged());
            ui.end_row();

            ui.label(tr("行间距", "Line spacing"));
            ui.spacing_mut().slider_width = 200.0;
            ui.visuals_mut().widgets.inactive.bg_fill = palette().border;
            let line = ui.add(
                egui::Slider::new(
                    &mut state.settings.line_height,
                    MIN_LINE_HEIGHT..=MAX_LINE_HEIGHT,
                )
                .step_by(0.1)
                .fixed_decimals(1)
                .trailing_fill(true),
            );
            if line.changed() {
                // rustick-app/src/theme.rs set_note_line_height
                theme::set_note_line_height(state.settings.line_height);
            }
            line_done =
                line.drag_stopped() || (line.changed() && !line.dragged());
            ui.end_row();
        });
    ui.add_space(14.0);
    ui.label(
        RichText::new(tr(
            "便签正文预览：今天要做的事\nRustick 行间距 123",
            "Preview: things to do today\nRustick line spacing 123",
        ))
        .text_style(theme::note_text())
        .line_height(Some(theme::note_line_height(state.settings.font_size))),
    );
    if font_changed {
        // rustick-app/src/theme.rs apply
        theme::apply(ui.ctx(), &state.settings);
    }
    if theme_changed {
        // rustick-app/src/theme.rs set_theme
        theme::set_theme(ui.ctx(), &state.settings.theme);
        // 设置窗口和管理器窗口的标题栏按钮一起切换。
        for id in [ui.ctx().viewport_id(), ViewportId::ROOT] {
            ui.ctx().send_viewport_cmd_to(
                id,
                ViewportCommand::SetTheme(palette().window),
            );
        }
    }
    if language_changed {
        // rustick-app/src/app.rs handle_actions
        actions.push(AppAction::LanguageChanged);
    }
    if font_changed || size_done || line_done || language_changed || theme_changed {
        // rustick-store/src/sqlite.rs NoteStore::save_settings
        state.status = store
            .save_settings(&state.settings)
            .err()
            .map(|e| format!("{}: {e}", tr("保存失败", "Save failed")));
    }
    if let Some(status) = &state.status {
        ui.label(RichText::new(status).color(palette().danger));
    }
}

fn show_sync_tab(
    ui: &mut egui::Ui,
    store: &SqliteStore,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    ui.label(
        RichText::new(tr(
            "连接自建服务器后，便签会在多台设备之间同步。窗口位置仍只保存在本机。",
            "Connect to your server to sync notes across devices. Window positions stay local.",
        ))
        .color(palette().muted)
        .size(12.5),
    );
    ui.add_space(12.0);

    let mut changed = false;
    egui::Grid::new("settings_grid")
        .num_columns(2)
        .spacing([12.0, 10.0])
        .show(ui, |ui| {
            ui.label(tr("服务器地址", "Server"));
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut state.settings.server_url)
                        .hint_text("http://127.0.0.1:8787")
                        .margin(Margin::symmetric(10, 6))
                        .desired_width(f32::INFINITY),
                )
                .changed();
            ui.end_row();

            ui.label(tr("用户名", "Username"));
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut state.settings.username)
                        .margin(Margin::symmetric(10, 6))
                        .desired_width(f32::INFINITY),
                )
                .changed();
            ui.end_row();

            ui.label(tr("密码", "Password"));
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut state.settings.password)
                        .password(true)
                        .margin(Margin::symmetric(10, 6))
                        .desired_width(f32::INFINITY),
                )
                .changed();
            ui.end_row();

            ui.label(tr("设备 ID", "Device ID"));
            ui.label(
                RichText::new(state.settings.device_id.to_string())
                    .color(palette().muted)
                    .size(12.0),
            );
            ui.end_row();
        });
    if changed {
        state.settings_dirty = true;
        state.status = None;
    }

    ui.add_space(10.0);
    let status_text = if state.sync_busy {
        tr("正在同步…", "Syncing…").to_string()
    } else if state.sync_connected {
        tr("已连接", "Connected").to_string()
    } else {
        tr("未连接", "Not connected").to_string()
    };
    ui.label(RichText::new(status_text).color(palette().muted).size(12.5));
    if state.sync_connected {
        let live_text = if state.sync_live {
            tr("长连接在线", "Live connection online")
        } else {
            tr("长连接重连中", "Live connection reconnecting")
        };
        ui.label(RichText::new(live_text).color(palette().muted).size(12.0));
    }
    if let Some(last) = state.last_sync_at {
        ui.label(
            RichText::new(format!(
                "{} {}",
                tr("上次同步", "Last sync"),
                last.format("%Y-%m-%d %H:%M:%S")
            ))
            .color(palette().muted)
            .size(12.0),
        );
    }

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                state.settings_dirty,
                egui::Button::new(tr("保存设置", "Save")).min_size(Vec2::new(88.0, 28.0)),
            )
            .clicked()
        {
            match store.save_settings(&state.settings) {
                Ok(()) => {
                    state.settings_dirty = false;
                    state.status = Some(tr("设置已保存", "Settings saved").into());
                }
                Err(e) => state.status = Some(format!("{}: {e}", tr("保存失败", "Save failed"))),
            }
        }
        if ui
            .add_enabled(
                !state.sync_busy,
                egui::Button::new(tr("注册", "Register")).min_size(Vec2::new(72.0, 28.0)),
            )
            .clicked()
        {
            actions.push(AppAction::RegisterSync);
        }
        if ui
            .add_enabled(
                !state.sync_busy,
                egui::Button::new(tr("连接", "Connect")).min_size(Vec2::new(72.0, 28.0)),
            )
            .clicked()
        {
            actions.push(AppAction::ConnectSync);
        }
        if ui
            .add_enabled(
                !state.sync_busy && state.sync_connected,
                egui::Button::new(tr("立即同步", "Sync now")).min_size(Vec2::new(88.0, 28.0)),
            )
            .clicked()
        {
            actions.push(AppAction::SyncNow);
        }
        if ui
            .add_enabled(
                !state.sync_busy && state.sync_connected,
                egui::Button::new(tr("断开", "Disconnect")).min_size(Vec2::new(72.0, 28.0)),
            )
            .clicked()
        {
            actions.push(AppAction::DisconnectSync);
        }
    });
    if let Some(status) = &state.status {
        ui.add_space(8.0);
        ui.label(RichText::new(status).color(palette().muted));
    }
}

fn show_about_tab(ui: &mut egui::Ui, state: &mut ManagerState) {
    let icon = state.about_icon.get_or_insert_with(|| {
        // rustick-app/src/tray.rs app_icon_rgba
        let (rgba, width, height) = crate::tray::app_icon_rgba();
        let size = [width as usize, height as usize];
        ui.ctx().load_texture(
            "about-icon",
            egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
            // 原图远大于显示尺寸，不用 mipmap 缩小后边缘会有锯齿。
            egui::TextureOptions {
                mipmap_mode: Some(egui::TextureFilter::Linear),
                ..egui::TextureOptions::LINEAR
            },
        )
    });
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.add_space(8.0);
        ui.image((icon.id(), Vec2::splat(96.0)));
        ui.add_space(4.0);
        ui.label(RichText::new("Rustick").font(theme::bold(20.0)));
        ui.label(
            RichText::new(format!(
                "{} {}",
                tr("版本", "Version"),
                env!("CARGO_PKG_VERSION")
            ))
            .color(palette().muted)
            .size(12.5),
        );
        ui.add_space(10.0);
        ui.label(
            RichText::new(tr(
                "本地保存的桌面便签，支持 Markdown 与图片",
                "Local-first desktop notes with Markdown and images",
            ))
            .size(13.0),
        );
        ui.label(
            RichText::new(tr("MIT 许可证", "MIT License"))
                .color(palette().muted)
                .size(12.0),
        );
    });
}
