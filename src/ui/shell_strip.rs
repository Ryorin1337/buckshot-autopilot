use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText,
    Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::engine::{deduce_slot_display, GameState, SlotDisplay, MAX_SHELLS};

use super::theme::{
    bg_recessed, BRASS, CRIMSON, HAIRLINE, STEEL_BLUE, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

/// 醒目实时实/空弹计数器 + 8 槽物理霰弹架（明确标出直接观测与逻辑确切推断出的弹种）
pub fn draw_shell_strip(ui: &mut Ui, state: &GameState, slot0_live_prob: f64, alpha: u8) {
    let total = state.total_shells().min(MAX_SHELLS);
    let slots = deduce_slot_display(state);

    // 1. 顶部醒目大号实/空弹计数条
    ui.horizontal(|ui| {
        // 实弹计数块
        Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(150, 42, 38, 225))
            .stroke(Stroke::new(1.0_f32, CRIMSON))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::symmetric(7, 2))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!("实弹 {}", state.live))
                        .monospace()
                        .strong()
                        .size(13.5)
                        .color(TEXT_PRIMARY),
                );
            });

        // 空弹计数块
        Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(44, 86, 128, 225))
            .stroke(Stroke::new(1.0_f32, STEEL_BLUE))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::symmetric(7, 2))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!("空弹 {}", state.blank))
                        .monospace()
                        .strong()
                        .size(13.5)
                        .color(TEXT_PRIMARY),
                );
            });

        ui.label(
            RichText::new(format!("共{total}发"))
                .monospace()
                .size(11.0)
                .color(TEXT_SECONDARY),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let pct = slot0_live_prob * 100.0;
            let col = if total == 0 {
                TEXT_MUTED
            } else if pct >= 99.9 {
                CRIMSON
            } else if pct <= 0.1 {
                STEEL_BLUE
            } else if pct >= 60.0 {
                CRIMSON
            } else if pct <= 40.0 {
                STEEL_BLUE
            } else {
                BRASS
            };
            let txt = if total == 0 {
                "弹匣已空".to_string()
            } else {
                format!("第1发实弹 {pct:.1}%")
            };
            ui.label(RichText::new(txt).monospace().strong().size(12.0).color(col));
        });
    });

    ui.add_space(5.0);

    // 2. 8 槽物理霰弹架（含槽位序号、直接已知、逻辑确切推断标注）
    let avail_w = ui.available_width();
    let rack_h = 54.0;
    let (rack_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, rack_h), Sense::hover());
    let painter = ui.painter_at(rack_rect);

    painter.rect_filled(rack_rect, CornerRadius::same(4), bg_recessed(alpha));
    painter.rect_stroke(
        rack_rect,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, HAIRLINE),
        StrokeKind::Inside,
    );

    let pad_x = 6.0;
    let gap = 5.0;
    let bay_w = (rack_rect.width() - pad_x * 2.0 - gap * 7.0) / 8.0;
    let num_h = 12.0;
    let bay_h = rack_h - num_h - 8.0;

    let mut deduced_count = 0usize;

    for i in 0..MAX_SHELLS {
        let x = rack_rect.left() + pad_x + (bay_w + gap) * (i as f32);
        let num_y = rack_rect.top() + 2.0;
        let bay_y = rack_rect.top() + num_h + 3.0;
        let bay = Rect::from_min_size(Pos2::new(x, bay_y), Vec2::new(bay_w, bay_h));

        // 槽位序号 #1..#8
        painter.text(
            Pos2::new(bay.center().x, num_y + num_h * 0.5),
            Align2::CENTER_CENTER,
            format!("{}", i + 1),
            FontId::monospace(9.5),
            if i == 0 && total > 0 {
                BRASS
            } else if i < total {
                TEXT_SECONDARY
            } else {
                Color32::from_rgb(66, 62, 56)
            },
        );

        let display = slots[i];
        match display {
            SlotDisplay::Empty => {
                painter.rect_filled(
                    bay,
                    CornerRadius::same(3),
                    Color32::from_rgba_unmultiplied(20, 19, 18, 150),
                );
                painter.rect_stroke(
                    bay,
                    CornerRadius::same(3),
                    Stroke::new(1.0_f32, Color32::from_rgb(38, 36, 33)),
                    StrokeKind::Inside,
                );
            }
            _ => {
                let is_deduced = matches!(
                    display,
                    SlotDisplay::DeducedLive | SlotDisplay::DeducedBlank
                );
                if is_deduced {
                    deduced_count += 1;
                }

                let (hull_fill, hull_stroke, glyph, text_col) = match display {
                    SlotDisplay::KnownLive => (
                        Color32::from_rgba_unmultiplied(195, 56, 50, 238),
                        CRIMSON,
                        "实",
                        TEXT_PRIMARY,
                    ),
                    SlotDisplay::KnownBlank => (
                        Color32::from_rgba_unmultiplied(58, 114, 168, 238),
                        STEEL_BLUE,
                        "空",
                        TEXT_PRIMARY,
                    ),
                    SlotDisplay::DeducedLive => (
                        Color32::from_rgba_unmultiplied(148, 46, 44, 215),
                        BRASS,
                        "推实",
                        TEXT_PRIMARY,
                    ),
                    SlotDisplay::DeducedBlank => (
                        Color32::from_rgba_unmultiplied(46, 88, 132, 215),
                        BRASS,
                        "推空",
                        TEXT_PRIMARY,
                    ),
                    SlotDisplay::Unknown => (
                        Color32::from_rgba_unmultiplied(40, 38, 35, 235),
                        Color32::from_rgb(84, 78, 70),
                        "?",
                        TEXT_MUTED,
                    ),
                    SlotDisplay::Empty => unreachable!(),
                };

                painter.rect_filled(bay, CornerRadius::same(3), hull_fill);

                // 如果是逻辑确切推断出的弹种，顶部画一条黄铜标识线区分“直接看到”
                if is_deduced {
                    let top_bar = Rect::from_min_max(
                        Pos2::new(bay.left() + 1.0, bay.top() + 1.0),
                        Pos2::new(bay.right() - 1.0, bay.top() + 3.5),
                    );
                    painter.rect_filled(top_bar, CornerRadius::same(1), BRASS);
                }

                // 霰弹底部黄铜底缘
                let brass_h = 6.5;
                let brass_rect = Rect::from_min_max(
                    Pos2::new(bay.left() + 1.0, bay.bottom() - brass_h),
                    Pos2::new(bay.right() - 1.0, bay.bottom() - 1.0),
                );
                painter.rect_filled(brass_rect, CornerRadius::same(1), BRASS);

                let border = if i == 0 {
                    Stroke::new(
                        1.6_f32,
                        if state.is_inverted {
                            BRASS
                        } else {
                            TEXT_PRIMARY
                        },
                    )
                } else {
                    Stroke::new(1.0_f32, hull_stroke)
                };
                painter.rect_stroke(bay, CornerRadius::same(3), border, StrokeKind::Inside);

                let font_sz = if is_deduced { 10.0 } else { 11.5 };
                painter.text(
                    Pos2::new(bay.center().x, bay.top() + (bay_h - brass_h) * 0.54),
                    Align2::CENTER_CENTER,
                    glyph,
                    FontId::proportional(font_sz),
                    text_col,
                );
            }
        }
    }

    if state.is_inverted || deduced_count > 0 {
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            if state.is_inverted {
                ui.label(
                    RichText::new("⚡ 第1发处于盲逆转态")
                        .size(10.5)
                        .color(BRASS),
                );
            }
            if deduced_count > 0 {
                ui.label(
                    RichText::new(format!("✓ 已逻辑确切推断 {deduced_count} 发弹种"))
                        .size(10.5)
                        .color(BRASS),
                );
            }
        });
    }
}
