use crate::core::{Notice, NoticeLevel};
use crate::palette::Palette;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, TopBottomPanel, Vec2, ViewportCommand,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WINDOW_WIDTH: f32 = 500.0;
const TITLEBAR_HEIGHT: f32 = 40.0;

pub struct DeraApp {
    tx: Sender<Notice>,
    rx: Receiver<Notice>,
    notice: Option<Notice>,
    dark: bool,
    dns: bool,
    dev: bool,
    auto: bool,
    icon: Option<TextureHandle>,
    background: bool,
    did_initial_hide: bool,
    quitting: bool,
    last_core_notice_seq: u64,
    last_tip_mode: Option<bool>,
    last_theme_check: Instant,
    last_fit_height: Option<f32>,
    hwnd: isize,
}

pub fn family_semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

fn font_semibold(size: f32) -> FontId {
    FontId::new(size, family_semibold())
}

fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

fn install_fonts(ctx: &egui::Context) {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let font_dir = std::path::PathBuf::from(windir).join("Fonts");
    let mut fonts = FontDefinitions::default();
    let mut loaded_regular = false;
    let mut loaded_semibold = false;
    if let Ok(bytes) = std::fs::read(font_dir.join("segoeui.ttf")) {
        fonts
            .font_data
            .insert("segoe".to_string(), Arc::new(FontData::from_owned(bytes)));
        loaded_regular = true;
    }
    if let Ok(bytes) = std::fs::read(font_dir.join("seguisb.ttf")) {
        fonts.font_data.insert(
            "segoe_semibold".to_string(),
            Arc::new(FontData::from_owned(bytes)),
        );
        loaded_semibold = true;
    }
    if loaded_regular {
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, "segoe".to_string());
        }
    }
    let mut semibold_family = Vec::new();
    if loaded_semibold {
        semibold_family.push("segoe_semibold".to_string());
    }
    if loaded_regular {
        semibold_family.push("segoe".to_string());
    }
    if let Some(defaults) = fonts.families.get(&FontFamily::Proportional) {
        semibold_family.extend(defaults.iter().cloned());
    }
    if !semibold_family.is_empty() {
        fonts.families.insert(family_semibold(), semibold_family);
    }
    ctx.set_fonts(fonts);
}

pub fn load_icon_data() -> Option<egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../assets/app.png"))
        .ok()?
        .to_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

fn apply_style(ctx: &egui::Context, palette: &Palette, dark: bool) {
    let mut style = (*ctx.style()).clone();
    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.dark_mode = dark;
    style.visuals.panel_fill = palette.bg;
    style.visuals.window_fill = palette.bg;
    style.visuals.extreme_bg_color = palette.bg;
    style.visuals.override_text_color = Some(palette.text);
    style.visuals.selection.bg_fill = palette.accent;
    style.spacing.item_spacing = Vec2::ZERO;
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    ctx.set_style(style);
}

fn card_frame(palette: &Palette) -> Frame {
    Frame::NONE
        .fill(palette.card)
        .stroke(Stroke::new(1.0_f32, palette.card_stroke))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(16))
}

impl DeraApp {
    pub fn new(cc: &eframe::CreationContext<'_>, background: bool) -> Self {
        let ctx = cc.egui_ctx.clone();
        install_fonts(&ctx);
        let hwnd = cc
            .window_handle()
            .ok()
            .map(|handle| match handle.as_raw() {
                RawWindowHandle::Win32(win32) => win32.hwnd.get(),
                _ => 0,
            })
            .unwrap_or(0);
        crate::tray::set_context(&ctx);
        crate::tray::set_main_window(hwnd);
        crate::tray::init();
        crate::winutil::remove_native_caption(hwnd);
        crate::single::start_listener(ctx.clone());
        let image = image::load_from_memory(include_bytes!("../assets/app.png"))
            .ok()
            .map(|img| img.to_rgba8());
        let icon = image.map(|image| {
            let (width, height) = image.dimensions();
            ctx.load_texture(
                "deradns_icon",
                egui::ColorImage::from_rgba_unmultiplied(
                    [width as usize, height as usize],
                    image.as_raw(),
                ),
                TextureOptions::LINEAR,
            )
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let dark = !crate::winutil::apps_use_light_theme();
        let mut app = Self {
            tx,
            rx,
            notice: None,
            dark,
            dns: crate::settings::default_comss_dns(),
            dev: crate::settings::default_devtools() && crate::envtools::dev_proxy_url().is_some(),
            auto: crate::settings::default_autostart(),
            icon,
            background,
            did_initial_hide: false,
            quitting: false,
            last_core_notice_seq: crate::core::notice_seq(),
            last_tip_mode: None,
            last_theme_check: Instant::now(),
            last_fit_height: None,
            hwnd,
        };
        apply_style(&ctx, &Palette::for_mode(dark), dark);
        crate::tray::set_tip(false);
        app.last_tip_mode = Some(false);
        app
    }

    fn palette(&self) -> Palette {
        Palette::for_mode(self.dark)
    }

    fn poll_background_state(&mut self, ctx: &egui::Context) {
        if self.last_theme_check.elapsed() >= Duration::from_millis(350) {
            self.last_theme_check = Instant::now();
            let dark = !crate::winutil::apps_use_light_theme();
            if dark != self.dark {
                self.dark = dark;
                apply_style(ctx, &Palette::for_mode(dark), dark);
            }
        }
        let on = crate::core::is_on();
        if self.last_tip_mode != Some(on) {
            self.last_tip_mode = Some(on);
            crate::tray::set_tip(on);
        }
        let seq = crate::core::notice_seq();
        if seq != self.last_core_notice_seq {
            self.last_core_notice_seq = seq;
            if let Some(notice) = crate::core::latest_notice() {
                self.notice = Some(notice);
            }
        }
        while let Ok(notice) = self.rx.try_recv() {
            self.notice = Some(notice);
        }
        if crate::single::take_show_request() {
            crate::tray::show_main_window();
        }
        let events = crate::tray::take_events();
        for event in events {
            match event {
                crate::tray::TrayEvent::Show => crate::tray::show_main_window(),
                crate::tray::TrayEvent::Exit => {
                    if !self.quitting {
                        crate::core::exit_cleanup("выход из приложения");
                        crate::tray::destroy();
                        crate::single::shutdown();
                        self.quitting = true;
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
            }
        }
    }

    fn fit_window_height(&mut self, ctx: &egui::Context, content_height: f32) {
        let target = (TITLEBAR_HEIGHT + content_height).ceil();
        if self
            .last_fit_height
            .is_some_and(|height| (height - target).abs() < 0.5)
        {
            return;
        }
        self.last_fit_height = Some(target);
        let width = ctx
            .input(|input| input.viewport().inner_rect.map(|rect| rect.width()))
            .unwrap_or(WINDOW_WIDTH);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(width, target)));
    }

    fn draw_titlebar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, palette: &Palette) {
        let rect = ui.max_rect();
        let painter = ui.painter();
        let icon_rect = Rect::from_min_size(rect.min + Vec2::new(14.0, 12.0), Vec2::splat(16.0));
        if let Some(icon) = &self.icon {
            painter.image(
                icon.id(),
                icon_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            painter.rect_filled(icon_rect, CornerRadius::same(4), palette.accent);
        }
        painter.text(
            Pos2::new(rect.left() + 40.0, rect.center().y),
            Align2::LEFT_CENTER,
            "DeraDNS",
            font_regular(13.0),
            palette.text,
        );
        let close_width = 46.0;
        let min_width = 46.0;
        let close_rect = Rect::from_min_max(
            Pos2::new(rect.right() - close_width, rect.top()),
            Pos2::new(rect.right(), rect.bottom()),
        );
        let min_rect = Rect::from_min_max(
            Pos2::new(rect.right() - close_width - min_width, rect.top()),
            Pos2::new(rect.right() - close_width, rect.bottom()),
        );
        let drag_rect = Rect::from_min_max(
            rect.min,
            Pos2::new(rect.right() - close_width - min_width, rect.bottom()),
        );
        let drag = ui.interact(drag_rect, ui.id().with("titlebar_drag"), Sense::drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let min_resp = ui.interact(min_rect, ui.id().with("titlebar_min"), Sense::click());
        if min_resp.hovered() {
            ui.painter()
                .rect_filled(min_rect, CornerRadius::ZERO, palette.control_hover);
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let min_color = if min_resp.hovered() {
            palette.text
        } else {
            palette.secondary
        };
        ui.painter().line_segment(
            [
                Pos2::new(min_rect.center().x - 5.0, min_rect.center().y),
                Pos2::new(min_rect.center().x + 5.0, min_rect.center().y),
            ],
            Stroke::new(1.2_f32, min_color),
        );
        if min_resp.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let close_resp = ui.interact(close_rect, ui.id().with("titlebar_close"), Sense::click());
        if close_resp.hovered() {
            ui.painter()
                .rect_filled(close_rect, CornerRadius::ZERO, palette.close_hover);
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let close_color = if close_resp.hovered() {
            Color32::WHITE
        } else {
            palette.secondary
        };
        let center = close_rect.center();
        ui.painter().line_segment(
            [
                Pos2::new(center.x - 5.0, center.y - 5.0),
                Pos2::new(center.x + 5.0, center.y + 5.0),
            ],
            Stroke::new(1.2_f32, close_color),
        );
        ui.painter().line_segment(
            [
                Pos2::new(center.x + 5.0, center.y - 5.0),
                Pos2::new(center.x - 5.0, center.y + 5.0),
            ],
            Stroke::new(1.2_f32, close_color),
        );
        if close_resp.clicked() {
            crate::tray::hide_main_window();
        }
    }

    fn draw_notice(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let Some(notice) = self.notice.clone() else {
            return;
        };
        let painter = ui.painter().clone();
        let width = ui.available_width();
        let text_width = (width - 14.0 - 22.0 - 10.0 - 34.0 - 10.0).max(80.0);
        let text_color = palette.text;
        let galley = painter.layout(
            notice.text.clone(),
            font_regular(13.5),
            text_color,
            text_width,
        );
        let height = (galley.size().y + 20.0).max(42.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let (fill, border, accent) = notice_colors(notice.level, self.dark, palette);
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(4), fill);
        painter.rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let icon_center = Pos2::new(rect.left() + 25.0, rect.center().y);
        painter.circle_filled(icon_center, 7.5, accent);
        let stroke = Stroke::new(1.5_f32, Color32::WHITE);
        match notice.level {
            NoticeLevel::Success => {
                painter.line_segment(
                    [
                        icon_center + Vec2::new(-3.2, 0.2),
                        icon_center + Vec2::new(-0.7, 2.7),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        icon_center + Vec2::new(-0.7, 2.7),
                        icon_center + Vec2::new(3.7, -2.5),
                    ],
                    stroke,
                );
            }
            NoticeLevel::Error => {
                painter.line_segment(
                    [
                        icon_center + Vec2::new(-2.8, -2.8),
                        icon_center + Vec2::new(2.8, 2.8),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        icon_center + Vec2::new(2.8, -2.8),
                        icon_center + Vec2::new(-2.8, 2.8),
                    ],
                    stroke,
                );
            }
            NoticeLevel::Info => {
                painter.circle_filled(icon_center + Vec2::new(0.0, -3.0), 1.05, Color32::WHITE);
                painter.line_segment(
                    [
                        icon_center + Vec2::new(0.0, -0.9),
                        icon_center + Vec2::new(0.0, 3.5),
                    ],
                    stroke,
                );
            }
        }
        painter.galley(
            Pos2::new(
                rect.left() + 46.0,
                rect.top() + (height - galley.size().y) / 2.0,
            ),
            galley,
            text_color,
        );
        let close_rect = Rect::from_min_size(
            Pos2::new(rect.right() - 34.0, rect.top() + (height - 28.0) / 2.0),
            Vec2::splat(28.0),
        );
        let resp = ui.interact(close_rect, ui.id().with("notice_close"), Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let close_center = close_rect.center();
        let close_color = if resp.hovered() {
            palette.text
        } else {
            palette.secondary
        };
        painter.line_segment(
            [
                Pos2::new(close_center.x - 4.0, close_center.y - 4.0),
                Pos2::new(close_center.x + 4.0, close_center.y + 4.0),
            ],
            Stroke::new(1.2_f32, close_color),
        );
        painter.line_segment(
            [
                Pos2::new(close_center.x + 4.0, close_center.y - 4.0),
                Pos2::new(close_center.x - 4.0, close_center.y + 4.0),
            ],
            Stroke::new(1.2_f32, close_color),
        );
        if resp.clicked() {
            self.notice = None;
        }
    }

    fn draw_mode_card(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let on = crate::core::is_on();
        let busy = crate::core::is_busy();
        let mut clicked = false;
        card_frame(palette).show(ui, |ui| {
            ui.label(
                RichText::new("Режим DeraDNS")
                    .font(font_semibold(20.0))
                    .color(palette.text),
            );
            ui.add_space(8.0);
            let (row, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
            let painter = ui.painter().clone();
            let dot = Pos2::new(row.left() + 5.0, row.center().y);
            painter.circle_filled(
                dot,
                5.0,
                if on {
                    palette.success
                } else {
                    palette.disabled
                },
            );
            painter.text(
                Pos2::new(row.left() + 18.0, row.center().y),
                Align2::LEFT_CENTER,
                if on {
                    "Включён"
                } else {
                    "Выключен"
                },
                font_semibold(14.0),
                palette.text,
            );
            let button_rect = Rect::from_min_size(
                Pos2::new(row.right() - 130.0, row.top()),
                Vec2::new(130.0, 32.0),
            );
            if busy {
                draw_spinner(
                    &painter,
                    Pos2::new(button_rect.left() - 18.0, button_rect.center().y),
                    ui.input(|i| i.time),
                    palette.accent,
                );
            }
            let response = ui.interact(
                button_rect,
                ui.id().with("mode_button"),
                if busy { Sense::hover() } else { Sense::click() },
            );
            let fill = if busy {
                palette.accent_disabled
            } else if response.is_pointer_button_down_on() {
                palette.accent_pressed
            } else if response.hovered() {
                palette.accent_hover
            } else {
                palette.accent
            };
            ui.painter()
                .rect_filled(button_rect, CornerRadius::same(4), fill);
            let (label, text_color) = if busy {
                ("Подождите…", palette.on_accent_disabled)
            } else {
                (
                    if on {
                        "Выключить"
                    } else {
                        "Включить"
                    },
                    Color32::WHITE,
                )
            };
            paint_centered_text(
                ui.painter(),
                button_rect.center(),
                label,
                font_semibold(14.0),
                text_color,
            );
            if response.hovered() && !busy {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if response.clicked() && !busy {
                clicked = true;
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new("Бесплатно навсегда · все функции открыты")
                    .font(font_regular(14.0))
                    .color(palette.text),
            );
            if on {
                let current = crate::nodes::current();
                let (health, text) = crate::pass::summary(current.id);
                if !text.is_empty() && health != crate::pass::Health::Unknown {
                    ui.add_space(4.0);
                    let color = match health {
                        crate::pass::Health::Ok => palette.success,
                        crate::pass::Health::Problem => palette.error,
                        crate::pass::Health::Pending => palette.warning,
                        crate::pass::Health::Unknown => palette.secondary,
                    };
                    ui.label(RichText::new(text).font(font_regular(12.0)).color(color));
                }
            }
        });
        if clicked {
            crate::core::toggle_async();
        }
    }

    fn settings_row(
        ui: &mut egui::Ui,
        title: &str,
        subtitle: &str,
        on: bool,
        id: &str,
        palette: &Palette,
    ) -> bool {
        let width = ui.available_width();
        let wrap_width = (width - 52.0).max(80.0);
        let painter = ui.painter().clone();
        let title_galley = painter.layout(
            title.to_string(),
            font_semibold(14.0),
            palette.text,
            wrap_width,
        );
        let caption_galley = painter.layout(
            subtitle.to_string(),
            font_regular(12.0),
            palette.secondary,
            wrap_width,
        );
        let title_h = title_galley.size().y;
        let caption_h = caption_galley.size().y;
        let height = (title_h + 2.0 + caption_h).max(20.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let painter = ui.painter().clone();
        painter.galley(rect.min, title_galley, palette.text);
        painter.galley(
            Pos2::new(rect.left(), rect.top() + title_h + 2.0),
            caption_galley,
            palette.secondary,
        );
        let center = Pos2::new(rect.right() - 20.0, rect.center().y);
        let track = Rect::from_center_size(center, Vec2::new(40.0, 20.0));
        let response = ui.interact(
            track.expand2(Vec2::new(5.0, 6.0)),
            ui.id().with(id),
            Sense::click(),
        );
        let fill = if on {
            if response.is_pointer_button_down_on() {
                palette.accent_pressed
            } else if response.hovered() {
                palette.accent_hover
            } else {
                palette.accent
            }
        } else if response.is_pointer_button_down_on() {
            palette.toggle_off_pressed
        } else if response.hovered() {
            palette.toggle_off_hover
        } else {
            palette.toggle_off
        };
        painter.rect_filled(track, CornerRadius::same(10), fill);
        let knob_x = if on {
            track.right() - 10.0
        } else {
            track.left() + 10.0
        };
        let knob_color = if on {
            Color32::WHITE
        } else if response.hovered() {
            palette.knob_off_hover
        } else {
            palette.knob_off
        };
        painter.circle_filled(Pos2::new(knob_x, center.y), 6.0, knob_color);
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        response.clicked()
    }

    fn draw_settings_card(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let mut toggled_dns = false;
        let mut toggled_dev = false;
        let mut toggled_auto = false;
        card_frame(palette).show(ui, |ui| {
            toggled_dns = Self::settings_row(
                ui,
                "DeraDNS для программ без поддержки прокси",
                "ChatGPT и Codex из Microsoft Store, Antigravity, Cursor, Copilot. Без него в ChatGPT не грузятся настройки и модели.",
                self.dns,
                "dns_switch",
                palette,
            );
            ui.add_space(10.0);
            toggled_dev = Self::settings_row(
                ui,
                "Консольный Codex и инструменты разработчика",
                "Переменные HTTP_PROXY и HTTPS_PROXY для программ, которые не видят системный прокси. Действует на все такие программы.",
                self.dev,
                "dev_switch",
                palette,
            );
            ui.add_space(10.0);
            toggled_auto = Self::settings_row(
                ui,
                "Запускаться при входе в Windows",
                "Режим работает, пока DeraDNS запущен (значок у часов)",
                self.auto,
                "auto_switch",
                palette,
            );
        });
        if toggled_dns {
            self.dns = !self.dns;
            let on = self.dns;
            crate::settings::set("comssDns", serde_json::Value::Bool(on));
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                crate::dns::sync("переключатель в окне", None);
                let applied = crate::dns::applied();
                if on && !applied && crate::core::is_on() {
                    let _ = tx.send(Notice {
                        text: "Не удалось применить правила DNS. Проверьте права администратора."
                            .into(),
                        level: NoticeLevel::Error,
                    });
                    return;
                }
                let text = if on {
                    if applied {
                        "Готово. Полностью закройте ChatGPT (включая значок у часов) и откройте заново."
                    } else {
                        "Настройка сохранена – включится вместе с режимом DeraDNS."
                    }
                } else {
                    "DeraDNS DNS для программ без поддержки прокси выключен."
                };
                let _ = tx.send(Notice {
                    text: text.to_string(),
                    level: NoticeLevel::Info,
                });
            });
        }
        if toggled_dev && !self.dev && crate::envtools::dev_proxy_url().is_none() {
            let _ = self.tx.send(Notice {
                text: "Задайте DERADNS_DEV_USER и DERADNS_DEV_SECRET в переменных пользователя Windows.".into(),
                level: NoticeLevel::Error,
            });
        } else if toggled_dev {
            self.dev = !self.dev;
            let on = self.dev;
            crate::settings::set("devToolsProxy", serde_json::Value::Bool(on));
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = crate::envtools::sync("переключатель в окне", None);
                let applied = crate::envtools::devtools_applied();
                if applied != (on && crate::core::is_on()) {
                    let _ = tx.send(Notice {
                        text: "Не удалось изменить переменные прокси. Проверьте права записи."
                            .into(),
                        level: NoticeLevel::Error,
                    });
                    return;
                }
                let text = if on {
                    if applied {
                        "Готово. Перезапустите терминал и программы, которым нужен прокси."
                    } else {
                        "Настройка сохранена – переменные появятся при включении режима."
                    }
                } else {
                    "Поддержка отключена, переменные окружения удалены."
                };
                let _ = tx.send(Notice {
                    text: text.to_string(),
                    level: NoticeLevel::Info,
                });
            });
        }
        if toggled_auto {
            self.auto = !self.auto;
            let on = self.auto;
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let ok = crate::autostart::apply(on);
                let text = if on {
                    if ok {
                        "DeraDNS будет запускаться при входе в Windows.".to_string()
                    } else {
                        "Не удалось включить автозапуск. Проверьте права администратора и повторите.".to_string()
                    }
                } else if ok {
                    "Автозапуск выключен: после перезагрузки запустите DeraDNS сами.".to_string()
                } else {
                    "Не удалось выключить автозапуск. Проверьте права администратора и повторите."
                        .to_string()
                };
                let _ = tx.send(Notice {
                    text,
                    level: if ok {
                        NoticeLevel::Info
                    } else {
                        NoticeLevel::Error
                    },
                });
            });
        }
    }

    fn draw_content(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let available = ui.available_width();
        let content_width = (available - 40.0).max(120.0);
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.vertical(|ui| {
                ui.set_width(content_width);
                ui.label(
                    RichText::new("ChatGPT, Claude, Gemini и другие ИИ-сервисы из России")
                        .font(font_semibold(14.0))
                        .color(palette.text),
                );
                if self.notice.is_some() {
                    ui.add_space(10.0);
                    self.draw_notice(ui, palette);
                }
                ui.add_space(10.0);
                self.draw_mode_card(ui, palette);
                ui.add_space(10.0);
                self.draw_settings_card(ui, palette);
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("DeraDNS {}", crate::settings::VERSION))
                        .font(font_regular(12.0))
                        .color(palette.tertiary),
                );
                ui.add_space(16.0);
            });
        });
    }
}

impl eframe::App for DeraApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        crate::winutil::remove_native_caption(self.hwnd);
        self.poll_background_state(ctx);
        if self.background && !self.did_initial_hide {
            self.did_initial_hide = true;
            crate::tray::hide_main_window();
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            crate::tray::hide_main_window();
            return;
        }
        let palette = self.palette();
        let rect = ctx.screen_rect();
        let [dawn, sky, dusk] = if self.dark {
            [[65, 36, 43], [25, 24, 46], [46, 39, 78]]
        } else {
            [[255, 222, 194], [255, 248, 242], [220, 218, 255]]
        };
        let mut mesh = egui::Mesh::default();
        for (pos, [r, g, b]) in [
            (rect.left_top(), dawn),
            (rect.right_top(), dusk),
            (rect.right_bottom(), dawn),
            (rect.left_bottom(), sky),
            (rect.center(), sky),
        ] {
            mesh.colored_vertex(pos, Color32::from_rgb(r, g, b));
        }
        for i in 0..4 {
            mesh.add_triangle(i, (i + 1) % 4, 4);
        }
        ctx.layer_painter(egui::LayerId::background()).add(mesh);
        TopBottomPanel::top("titlebar")
            .exact_height(TITLEBAR_HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                self.draw_titlebar(ctx, ui, &palette);
            });
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let output = ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        self.draw_content(ui, &palette);
                    });
                self.fit_window_height(ctx, output.content_size.y);
            });
        if crate::core::is_busy() {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }
}

fn draw_spinner(painter: &egui::Painter, center: Pos2, time: f64, color: Color32) {
    let radius = 9.0;
    let start = (time * 4.5) as f32;
    let sweep = 4.3f32;
    let steps = 20;
    let mut previous = None;
    for step in 0..=steps {
        let angle = start + sweep * (step as f32 / steps as f32);
        let point = Pos2::new(
            center.x + angle.cos() * radius,
            center.y + angle.sin() * radius,
        );
        if let Some(prev) = previous {
            painter.line_segment([prev, point], Stroke::new(2.0_f32, color));
        }
        previous = Some(point);
    }
}

fn paint_centered_text(
    painter: &egui::Painter,
    center: Pos2,
    text: &str,
    font_id: FontId,
    color: Color32,
) {
    let galley = painter.layout_no_wrap(text.to_owned(), font_id, color);
    let bounds = galley.mesh_bounds;
    let anchor = if bounds.is_finite() {
        bounds.center()
    } else {
        Pos2::ZERO + galley.size() / 2.0
    };
    painter.galley(center - anchor.to_vec2(), galley, color);
}

fn notice_colors(level: NoticeLevel, dark: bool, palette: &Palette) -> (Color32, Color32, Color32) {
    match level {
        NoticeLevel::Info => (
            if dark {
                Color32::from_rgb(44, 33, 26)
            } else {
                Color32::from_rgb(247, 242, 236)
            },
            palette.card_stroke,
            palette.accent,
        ),
        NoticeLevel::Success => (
            if dark {
                Color32::from_rgb(30, 44, 35)
            } else {
                Color32::from_rgb(238, 248, 241)
            },
            if dark {
                Color32::from_rgb(44, 86, 59)
            } else {
                Color32::from_rgb(185, 224, 197)
            },
            palette.success,
        ),
        NoticeLevel::Error => (
            if dark {
                Color32::from_rgb(51, 32, 28)
            } else {
                Color32::from_rgb(253, 237, 235)
            },
            if dark {
                Color32::from_rgb(94, 49, 42)
            } else {
                Color32::from_rgb(238, 190, 184)
            },
            palette.error,
        ),
    }
}
