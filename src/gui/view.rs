//! Drawing the window.

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontId, Frame, Layout, Margin, Pos2, Rect, Response,
    RichText, Role, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use super::theme::{self, bold, regular};
use super::{App, Busy, Dialog, Target};
use crate::encode::{Fit, H, Rotation, Slot, W};

const PADDING: f32 = 16.0;
const CONTROLS_WIDTH: f32 = 420.0;
const HEADER_HEIGHT: f32 = 40.0;
const FOOTER_HEIGHT: f32 = 26.0;
/// Around the picture, to look like the keyboard's screen.
const BEZEL: f32 = 14.0;
const CAPTION_HEIGHT: f32 = 28.0;

/// With this size the preview is exactly 320 x 480.
pub const WINDOW_SIZE: [f32; 2] = [
    3.0 * PADDING + CONTROLS_WIDTH + W as f32 + 2.0 * BEZEL + 4.0,
    2.0 * PADDING + HEADER_HEIGHT + FOOTER_HEIGHT + 600.0,
];
pub const MIN_WINDOW_SIZE: [f32; 2] = [3.0 * PADDING + CONTROLS_WIDTH + 180.0, 440.0];

impl App {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let window = ui.max_rect();
        ui.painter().rect_filled(window, 0.0, theme::BACKGROUND);
        let area = window.shrink(PADDING);
        let (header, area) = area.split_top_bottom_at_y(area.top() + HEADER_HEIGHT);
        let (body, footer) = area.split_top_bottom_at_y(area.bottom() - FOOTER_HEIGHT);
        let (preview, controls) = body.split_left_right_at_x(body.right() - CONTROLS_WIDTH);
        let preview = preview.with_max_x(preview.right() - PADDING);

        self.draw_header(ui, header);
        self.draw_screen(ui, preview);
        ui.scope_builder(UiBuilder::new().max_rect(controls), |ui| {
            self.draw_controls(ui)
        });
        ui.painter().text(
            footer.right_bottom(),
            Align2::RIGHT_BOTTOM,
            concat!(
                "v",
                env!("CARGO_PKG_VERSION"),
                "  ·  Ctrl+O open  ·  Ctrl+U upload"
            ),
            regular(theme::SMALL),
            theme::FAINT,
        );
        self.draw_dialog(ui.ctx());
    }

    fn draw_header(&self, ui: &mut Ui, area: Rect) {
        let line = Rect::from_min_size(area.min, vec2(area.width(), 28.0));
        let painter = ui.painter();
        let title = painter.text(
            line.left_center(),
            Align2::LEFT_CENTER,
            "L99 Screen",
            bold(20.0),
            theme::TEXT,
        );
        painter.text(
            pos2(title.right() + 10.0, line.center().y + 2.0),
            Align2::LEFT_CENTER,
            "picture & GIF uploader for the AULA L99",
            regular(theme::SMALL),
            theme::MUTED,
        );

        let (text, color) = match (&self.ports, self.connected_port()) {
            (None, _) => ("Looking for the keyboard…".to_owned(), theme::FAINT),
            (_, None) => ("Keyboard not connected".to_owned(), theme::ERROR),
            (_, Some(port)) => (
                format!("Connected · {}", port.trim_start_matches("/dev/")),
                theme::OK,
            ),
        };
        let galley = painter.layout_no_wrap(text.clone(), regular(theme::SMALL), theme::TEXT);
        let pill = Rect::from_min_max(
            pos2(line.right() - galley.size().x - 40.0, line.top() + 1.0),
            pos2(line.right(), line.bottom() - 1.0),
        );
        painter.rect(
            pill,
            6.0,
            theme::CARD,
            Stroke::new(1.0, theme::BORDER),
            StrokeKind::Inside,
        );
        painter.circle_filled(pos2(pill.left() + 16.0, pill.center().y), 4.0, color);
        let text_pos = pos2(pill.left() + 28.0, pill.center().y - galley.size().y / 2.0);
        painter.galley(text_pos, galley, theme::TEXT);
        let response = ui.interact(pill, ui.scope_id().with("connection"), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
    }

    // ---- the mock screen ---------------------------------------------------------------------

    fn draw_screen(&mut self, ui: &mut Ui, area: Rect) {
        let response = ui.interact(area, ui.scope_id().with("screen"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Choose a picture or GIF"));
        let hovering_file = ui.input(|input| !input.raw.hovered_files.is_empty());
        let highlighted = hovering_file || response.has_focus();

        // As large as possible in the screen's own shape.
        let size = vec2(W as f32, H as f32);
        let room = area.size() - vec2(0.0, CAPTION_HEIGHT) - Vec2::splat(2.0 * BEZEL + 4.0);
        let scale = (room / size).min_elem().max(0.25);
        let center = area.center() - vec2(0.0, CAPTION_HEIGHT / 2.0);
        let picture = Rect::from_center_size(center, (size * scale).floor());
        let bezel = picture.expand(BEZEL);

        let edge = if highlighted {
            theme::ACCENT
        } else {
            theme::BORDER
        };
        let painter = ui.painter_at(area);
        painter.rect(
            bezel,
            12.0,
            theme::BEZEL,
            Stroke::new(2.0, edge),
            StrokeKind::Inside,
        );

        let mut caption = "Exactly what the keyboard will show".to_owned();
        if let Some(preview) = &self.preview {
            let (texture, next_frame) = preview.current();
            let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            painter.image(texture.id(), picture, whole, Color32::WHITE);
            if let Some(time) = next_frame {
                ui.ctx().request_repaint_after(time);
            }
            if (scale - 1.0).abs() > 0.02 {
                caption = format!("Preview at {:.0}% · uploads at 320 × 480", scale * 100.0);
            }
        } else {
            draw_drop_hint(&painter, picture, highlighted);
        }

        let fits = |text: &str| text_width(ui, text, regular(theme::SMALL)) <= area.width();
        let caption = if fits(&caption) {
            caption.as_str()
        } else {
            "Preview"
        };
        painter.text(
            pos2(
                bezel.center().x,
                bezel.bottom() + CAPTION_HEIGHT / 2.0 + 2.0,
            ),
            Align2::CENTER_CENTER,
            caption,
            regular(theme::SMALL),
            theme::FAINT,
        );

        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.choose_file();
        }
    }

    // ---- controls ----------------------------------------------------------------------------

    fn draw_controls(&mut self, ui: &mut Ui) {
        let room = ui.available_height();
        let was_advanced = self.advanced;
        // Scrolls only if the window is too low for all controls.
        let content = egui::ScrollArea::vertical().show(ui, |ui| {
            ui.set_width(CONTROLS_WIDTH);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            card(ui, |ui| self.draw_file(ui));
            card(ui, |ui| self.draw_options(ui));
            card(ui, |ui| self.draw_advanced(ui));
            self.draw_upload(ui);
        });
        if self.advanced && !was_advanced {
            // How tall the new part is only shows once it has been laid out.
            let missing = content.content_size.y - room;
            if missing > 0.0 {
                self.grow_window(missing);
            }
        }
    }

    fn draw_file(&mut self, ui: &mut Ui) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        let mut name_area = row;
        let name = match &self.source {
            None => "No file chosen".to_owned(),
            Some(source) => {
                let badge = source.type_name();
                let width = text_width(ui, &badge, bold(theme::SMALL)) + 12.0;
                let (badge_area, rest) = row.split_left_right_at_x(row.left() + width);
                let badge_area = badge_area.shrink2(vec2(0.0, 2.0));
                ui.painter().rect_filled(badge_area, 0.0, theme::ACCENT);
                ui.painter().text(
                    badge_area.center(),
                    Align2::CENTER_CENTER,
                    badge,
                    bold(theme::SMALL),
                    Color32::WHITE,
                );
                name_area = rest.with_min_x(rest.left() + 8.0);
                let name = source
                    .path()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                shorten(&name, |text| {
                    text_width(ui, text, bold(15.0)) <= name_area.width()
                })
            }
        };
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(name_area)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| ui.label(RichText::new(name).font(bold(15.0))),
        );
        ui.add_space(8.0);

        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let (texts, button) = row.split_left_right_at_x(row.right() - 104.0);
        ui.scope_builder(UiBuilder::new().max_rect(texts), |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            match &self.source {
                None => {
                    muted(ui, "JPG · PNG · GIF · WebP · BMP");
                }
                Some(source) => {
                    let size = file_size(source.bytes);
                    muted(
                        ui,
                        format!("{} × {}  ·  {size}", source.width, source.height),
                    );
                    muted(ui, self.describe_upload());
                }
            }
        });
        let button = button.shrink2(vec2(0.0, 3.0));
        if flat_button(
            ui,
            button,
            "Browse…",
            regular(theme::BODY),
            &GHOST,
            true,
            None,
        )
        .clicked()
        {
            self.choose_file();
        }
    }

    /// For example "→ Animation · 12 frames · 1.2 s".
    fn describe_upload(&self) -> String {
        let Some(preview) = &self.preview else {
            return String::new();
        };
        let upload = &preview.upload;
        match upload.slot {
            Slot::Animation => format!(
                "→ Animation · {} frames · {:.1} s",
                upload.frames.len(),
                upload.total_ms() as f32 / 1000.0
            ),
            Slot::Picture => {
                let animated = self
                    .source
                    .as_ref()
                    .is_some_and(|source| source.is_animated());
                let note = if animated { " (first frame)" } else { "" };
                format!("→ Picture · 320 × 480{note}")
            }
        }
    }

    fn draw_options(&mut self, ui: &mut Ui) {
        section(ui, "FIT");
        let mut changed = segmented(
            ui,
            &mut self.fit,
            &[
                (Fit::Cover, "Fill"),
                (Fit::Contain, "Fit"),
                (Fit::Stretch, "Stretch"),
            ],
        );
        ui.add_space(12.0);
        section(ui, "ROTATE");
        changed |= segmented(
            ui,
            &mut self.rotation,
            &[
                (Rotation::None, "0°"),
                (Rotation::Right, "90°"),
                (Rotation::Half, "180°"),
                (Rotation::Left, "270°"),
            ],
        );
        ui.add_space(12.0);
        section(ui, "SEND TO");
        changed |= segmented(
            ui,
            &mut self.target,
            &[
                (Target::Automatic, "Automatic"),
                (Target::Picture, "Picture"),
                (Target::Animation, "Animation"),
            ],
        );
        ui.add_space(6.0);
        muted(
            ui,
            match self.preview.as_ref().map(|preview| preview.upload.slot) {
                None => "",
                Some(Slot::Animation) => "Goes to the animation slot. Your picture is kept.",
                Some(Slot::Picture) if self.target == Target::Animation => {
                    "Not an animation, so it goes to the picture slot."
                }
                Some(Slot::Picture) => "Goes to the picture slot. Your animation is kept.",
            },
        );
        if changed {
            self.render();
        }
    }

    fn draw_advanced(&mut self, ui: &mut Ui) {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        let response = ui
            .interact(row, ui.scope_id().with("advanced"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| {
            WidgetInfo::selected(Role::DisclosureTriangle, true, self.advanced, "Advanced")
        });
        let lit = response.hovered() || response.has_focus();
        let color = if lit { theme::TEXT } else { theme::MUTED };
        draw_arrow(
            ui.painter(),
            pos2(row.left() + 6.0, row.center().y),
            self.advanced,
            color,
        );
        let text_pos = pos2(row.left() + 20.0, row.center().y);
        let font = regular(theme::SMALL);
        ui.painter()
            .text(text_pos, Align2::LEFT_CENTER, "Advanced", font, color);
        if response.clicked() {
            self.advanced = !self.advanced;
        }
        if !self.advanced {
            return;
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let label = muted(ui, "Frame delay (ms)");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let field = egui::DragValue::new(&mut self.delay)
                    .range(0..=5000)
                    .speed(10)
                    .update_while_editing(false);
                let response = ui.add_sized([90.0, 26.0], field).labelled_by(label.id);
                // While dragging only the end counts, not every step on the way.
                if response.drag_stopped() || (response.changed() && !response.dragged()) {
                    self.render();
                }
            });
        });
        ui.add_space(2.0);
        muted(ui, "0 keeps the GIF's own timing");
        ui.add_space(8.0);
        // The row and the arrow button get the height of the text field.
        ui.spacing_mut().interact_size.y = 28.0;
        ui.horizontal(|ui| {
            let label = muted(ui, "Port");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let ports = self.ports.as_ref().map(|ports| ports.all.as_slice());
                let list = egui::ComboBox::from_id_salt("ports")
                    .selected_text("")
                    .width(0.0)
                    .show_ui(ui, |ui| {
                        for port in ports.unwrap_or_default() {
                            ui.selectable_value(&mut self.port, port.clone(), port);
                        }
                    });
                list.response
                    .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, "Choose a port"));
                let field =
                    egui::TextEdit::singleline(&mut self.port).margin(Margin::symmetric(8, 5));
                ui.add_sized([140.0, 28.0], field).labelled_by(label.id);
            });
        });
    }

    fn draw_upload(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        let text = match self.busy {
            Busy::Uploading(done) => format!("Uploading…  {}%", (done * 100.0) as u32),
            _ => "Upload to keyboard".to_owned(),
        };
        let (area, _) = ui.allocate_exact_size(vec2(CONTROLS_WIDTH, 46.0), Sense::hover());
        let enabled = self.can_upload();
        if flat_button(ui, area, &text, bold(16.0), &ACCENT, enabled, None).clicked() {
            self.upload();
        }
        if let Busy::Uploading(done) = self.busy {
            ui.add_space(10.0);
            let (bar, _) = ui.allocate_exact_size(vec2(CONTROLS_WIDTH, 6.0), Sense::hover());
            ui.painter().rect_filled(bar, 0.0, theme::FIELD);
            let done = bar.with_max_x(bar.left() + bar.width() * done);
            ui.painter().rect_filled(done, 0.0, theme::ACCENT);
        }
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(18.0, 16.0), Sense::hover());
            let center = pos2(dot.left() + 5.0, dot.center().y);
            ui.painter().circle_filled(center, 4.0, self.status_color);
            let text = RichText::new(&self.status)
                .size(theme::SMALL)
                .color(theme::MUTED);
            ui.add(egui::Label::new(text).wrap());
        });
    }

    // ---- messages ----------------------------------------------------------------------------

    fn draw_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.clone() else {
            return;
        };
        let frame = Frame::new()
            .fill(theme::CARD)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .inner_margin(20);
        let shown = egui::Modal::new(egui::Id::unique("dialog"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new("L99 Screen").font(bold(15.0)));
                ui.add_space(8.0);
                let text = match &dialog {
                    Dialog::Error(message) => message,
                    Dialog::AskAccess(_) => {
                        "Linux needs a one-time permission before this app can use the keyboard's \
                     screen.\n\nSet it up now? Your system will ask for your password once; after \
                     that it works without asking."
                    }
                };
                ui.label(text);
                ui.add_space(16.0);
                let (row, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                let button = |from_right: f32| {
                    let right = row.right() - from_right * 108.0;
                    Rect::from_min_max(pos2(right - 100.0, row.top()), pos2(right, row.bottom()))
                };
                let font = regular(theme::BODY);
                let (yes, no) = match dialog {
                    Dialog::Error(_) => ("OK", None),
                    Dialog::AskAccess(_) => ("Set it up", Some("Not now")),
                };
                let refused = no.is_some_and(|no| {
                    flat_button(ui, button(1.0), no, font.clone(), &GHOST, true, None).clicked()
                });
                let agreed = flat_button(ui, button(0.0), yes, font, &ACCENT, true, None);
                if ui.memory(|memory| memory.focused().is_none()) {
                    agreed.request_focus(); // so Enter answers
                }
                (agreed.clicked(), refused)
            });

        let (agreed, refused) = shown.inner;
        if agreed || refused || shown.should_close() {
            self.dialog = None;
            if let Dialog::AskAccess(port) = dialog {
                if agreed {
                    self.set_up_access(port);
                } else {
                    self.say("Upload cancelled: permission not set up.", theme::WARN);
                }
            }
        }
    }
}

// ---- small pieces ----------------------------------------------------------------------------

fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
        .size()
        .x
}

fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::MUTED))
}

fn section(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(bold(theme::SMALL))
            .color(theme::MUTED),
    );
    ui.add_space(6.0);
}

fn card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let border = Stroke::new(1.0, theme::BORDER);
    Frame::new()
        .fill(theme::CARD)
        .stroke(border)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
    ui.add_space(12.0);
}

/// Colours of a [`flat_button`].
struct Look {
    fill: Color32,
    hovered: Color32,
    pressed: Color32,
    disabled: Color32,
    text: Color32,
    disabled_text: Color32,
}

const GHOST: Look = Look {
    fill: theme::FIELD,
    hovered: theme::FIELD_HOVER,
    pressed: theme::FIELD_PRESSED,
    disabled: theme::FIELD,
    text: theme::TEXT,
    disabled_text: theme::FAINT,
};

const SEGMENT: Look = Look {
    text: theme::MUTED,
    ..GHOST
};

const ACCENT: Look = Look {
    fill: theme::ACCENT,
    hovered: theme::ACCENT_HOVER,
    pressed: theme::ACCENT_PRESSED,
    disabled: theme::ACCENT_DISABLED,
    text: Color32::WHITE,
    disabled_text: theme::ACCENT_DISABLED_TEXT,
};

/// `selected` is for buttons that are one of several choices.
fn flat_button(
    ui: &Ui,
    area: Rect,
    label: &str,
    font: FontId,
    look: &Look,
    enabled: bool,
    selected: Option<bool>,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(
        area,
        ui.scope_id().with(("button", area.min.x as i32, label)),
        sense,
    );
    response.widget_info(|| match selected {
        None => WidgetInfo::labeled(Role::Button, enabled, label),
        Some(selected) => WidgetInfo::selected(Role::RadioButton, enabled, selected, label),
    });
    let hovered = enabled && response.hovered();
    let fill = match () {
        () if !enabled => look.disabled,
        () if response.is_pointer_button_down_on() => look.pressed,
        () if hovered => look.hovered,
        () => look.fill,
    };
    let text = match () {
        () if !enabled => look.disabled_text,
        () if hovered && selected == Some(false) => theme::TEXT,
        () => look.text,
    };
    ui.painter().rect_filled(area, 0.0, fill);
    if response.has_focus() {
        let ring = Stroke::new(1.5, theme::TEXT);
        ui.painter()
            .rect_stroke(area.shrink(2.0), 0.0, ring, StrokeKind::Inside);
    }
    ui.painter()
        .text(area.center(), Align2::CENTER_CENTER, label, font, text);
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// A row of choices. Returns whether the choice changed.
fn segmented<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, choices: &[(T, &str)]) -> bool {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().rect_filled(bar, 0.0, theme::FIELD);
    let width = bar.width() / choices.len() as f32;
    let mut changed = false;
    for (i, &(choice, label)) in choices.iter().enumerate() {
        let left = bar.left() + i as f32 * width;
        let area = Rect::from_x_y_ranges(left..=left + width, bar.y_range()).shrink(2.0);
        let selected = *value == choice;
        let look = if selected { &ACCENT } else { &SEGMENT };
        let font = regular(theme::BODY);
        if flat_button(ui, area, label, font, look, true, Some(selected)).clicked() && !selected {
            *value = choice;
            changed = true;
        }
    }
    changed
}

fn draw_arrow(painter: &egui::Painter, center: Pos2, down: bool, color: Color32) {
    let points = if down {
        [vec2(-4.0, -2.0), vec2(4.0, -2.0), vec2(0.0, 3.0)]
    } else {
        [vec2(-2.0, -4.0), vec2(3.0, 0.0), vec2(-2.0, 4.0)]
    };
    let points = points.map(|offset| center + offset).to_vec();
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}

/// The empty screen: a dashed frame, a picture symbol and what to do.
fn draw_drop_hint(painter: &egui::Painter, screen: Rect, highlighted: bool) {
    let color = if highlighted {
        theme::ACCENT
    } else {
        theme::DASHES
    };
    let inset = (screen.width() / 16.0).clamp(8.0, 18.0);
    let frame = screen.shrink(inset);
    let corners = [
        frame.left_top(),
        frame.right_top(),
        frame.right_bottom(),
        frame.left_bottom(),
        frame.left_top(),
    ];
    painter.extend(Shape::dashed_line(
        &corners,
        Stroke::new(2.0, color),
        9.0,
        7.0,
    ));

    let center = screen.center() - vec2(0.0, 30.0);
    let line = Stroke::new(3.0, color);
    let at = |x: f32, y: f32| center + vec2(x, y);
    painter.rect_stroke(
        Rect::from_center_size(center, vec2(68.0, 52.0)),
        0.0,
        line,
        StrokeKind::Middle,
    );
    painter.circle_stroke(at(13.0, -9.0), 7.0, line);
    let hills = [
        (-30.0, 22.0),
        (-8.0, -2.0),
        (6.0, 12.0),
        (14.0, 4.0),
        (30.0, 22.0),
    ];
    painter.line(hills.map(|(x, y)| at(x, y)).to_vec(), line);

    let wide = screen.width() > 230.0;
    let (big, small) = if wide {
        (17.0, theme::BODY)
    } else {
        (13.0, 11.0)
    };
    let write = |y: f32, text: &str, font: FontId, color: Color32| {
        painter.text(at(0.0, y), Align2::CENTER_CENTER, text, font, color);
    };
    write(62.0, "Drop a picture or GIF", bold(big), theme::TEXT);
    write(90.0, "or click to browse", regular(small), theme::MUTED);
    if screen.height() > 300.0 {
        let position = pos2(center.x, frame.bottom() - 26.0);
        let font = regular(theme::SMALL);
        painter.text(
            position,
            Align2::CENTER_CENTER,
            "320 × 480",
            font,
            theme::FAINT,
        );
    }
}

fn file_size(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{} KB", (bytes as f64 / 1024.0).round().max(1.0))
    }
}

/// Cut a file name in the middle until it `fits`, always keeping the extension.
fn shorten(name: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(name) {
        return name.to_owned();
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    let letters: Vec<char> = stem.chars().collect();
    let end: String = letters[letters.len().saturating_sub(4)..].iter().collect();
    (1..=letters.len().saturating_sub(4))
        .rev()
        .map(|n| {
            format!(
                "{}…{end}{extension}",
                letters[..n].iter().collect::<String>()
            )
        })
        .find(|candidate| fits(candidate))
        .unwrap_or_else(|| format!("…{extension}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_keep_their_extension() {
        let up_to = |n: usize| move |text: &str| text.chars().count() <= n;
        assert_eq!(shorten("cat.jpg", up_to(10)), "cat.jpg");
        assert_eq!(shorten("a-very-long-name.jpg", up_to(12)), "a-v…name.jpg");
        assert_eq!(
            shorten("日本語のとても長い名前.png", up_to(11)),
            "日本…長い名前.png"
        );
        assert_eq!(shorten("a-very-long-name.jpg", up_to(1)), "….jpg");
        assert_eq!(shorten("no-extension-here", up_to(8)), "no-…here");
        assert_eq!(shorten(".hidden-long-name", up_to(8)), ".hi…name");
    }

    #[test]
    fn file_sizes() {
        assert_eq!(file_size(10), "1 KB");
        assert_eq!(file_size(96_256), "94 KB");
        assert_eq!(file_size(2_516_582), "2.4 MB");
    }
}
