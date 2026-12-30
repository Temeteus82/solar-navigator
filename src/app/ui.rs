use super::camera::toggle_camera_mode_impl;
use super::theme::{ACCENT, CARD_FILL, ON_ACCENT, WIDGET_BORDER};
use super::types::{
    AU_TO_SCENE_UNITS, AppStatus, BODIES, BodyKind, BodyRuntime, BodyTrails, CameraMode,
    DatePickerRange, HorizonsSyncState, KM_PER_AU, MAX_SIMULATION_RATE_MULTIPLIER,
    MIN_SIMULATION_RATE_MULTIPLIER, OrbitCameraState, RenderSettings, SECONDS_PER_DAY,
    SIDE_PANEL_WIDTH_PX, SimulationEpoch, SimulationState, TextureStatus,
};
use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, NaiveDate, Utc};
use egui_phosphor::fill as icon;

/// One-click simulation speeds, as multiples of real time.
const SPEED_PRESETS: [(&str, f64); 4] = [
    ("1×", 1.0),
    ("1 min/s", 60.0),
    ("1 h/s", 3_600.0),
    ("1 d/s", SECONDS_PER_DAY),
];

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_side_panel(
    mut contexts: EguiContexts,
    time: Res<Time>,
    app_status: Res<AppStatus>,
    mut horizons_sync: ResMut<HorizonsSyncState>,
    mut simulation_state: ResMut<SimulationState>,
    mut render_settings: ResMut<RenderSettings>,
    mut orbit_camera: ResMut<OrbitCameraState>,
    texture_status: Res<TextureStatus>,
    simulation_epoch: Res<SimulationEpoch>,
    date_picker_range: Res<DatePickerRange>,
    body_runtime: Res<BodyRuntime>,
    mut trails: ResMut<BodyTrails>,
    mut diagnostics_were_flagged: Local<bool>,
) -> Result {
    let mode_text = if app_status.spice_enabled {
        "SPICE"
    } else {
        "Fallback"
    };

    // Fonts, colours and spacing are set once by `theme::apply_theme`.
    let ctx = contexts.ctx_mut()?;
    let theme = ctx.theme();
    let panel_frame = egui::Frame::side_top_panel(&ctx.style_of(theme))
        .stroke(egui::Stroke::NONE)
        .inner_margin(egui::Margin {
            left: 12,
            right: 12,
            top: 14,
            bottom: 8,
        });

    // egui 0.35 unified Side/TopBottom/CentralPanel behind `Panel`, which is
    // shown inside a `Ui` rather than directly against the `Context`. Build a
    // full-viewport root `Ui` to anchor it to, matching bevy_egui's own
    // side_panel example.
    let mut viewport_ui = egui::Ui::new(
        ctx.clone(),
        egui::Id::new("navigator_root_ui"),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );

    egui::Panel::left("navigator_side_panel")
        .exact_size(SIDE_PANEL_WIDTH_PX)
        .resizable(false)
        .show_separator_line(false)
        .frame(panel_frame)
        .show(&mut viewport_ui, |ui| {
            ui.label(semibold("Solar Navigator").heading());

            // Primary navigation: a dropdown of every body, pinned above the
            // scrolling sections so it is always one click away.
            let target_label = ui.weak(format!("{} Target", icon::CROSSHAIR));
            let selected_name = simulation_state
                .selected_body_index
                .and_then(|index| BODIES.get(index))
                .map_or("Select a body…", |body| body.display_name);
            egui::ComboBox::from_id_salt("target_body")
                .selected_text(selected_name)
                .width(ui.available_width())
                // Let the list use the window's height so every group shows
                // without scrolling; egui clamps the popup to the screen. (An
                // infinite height is not honoured — it falls back to ~400 px.)
                .height(ctx.viewport_rect().height())
                .show_ui(ui, |ui| {
                    for (group, kind) in BodyKind::ALL.into_iter().enumerate() {
                        if group > 0 {
                            ui.separator();
                        }
                        ui.label(egui::RichText::new(kind.group_label()).small().strong());
                        for (index, body) in BODIES.iter().enumerate() {
                            if body.kind != kind {
                                continue;
                            }
                            let selected = simulation_state.selected_body_index == Some(index);
                            if ui.selectable_label(selected, body.display_name).clicked() {
                                simulation_state.jump_request = Some(index);
                            }
                        }
                    }
                })
                .response
                // Name the dropdown for screen readers (WCAG 3.3.2 / 4.1.2).
                .labelled_by(target_label.id);
            ui.add_space(4.0);

            // Everything below scrolls together so no section is ever clipped on
            // a short window.
            egui::ScrollArea::vertical()
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    card(ui, |ui| {
                        let elapsed_days = simulation_state.elapsed_simulation_days;
                        let current_utc = date_at(simulation_epoch.start_utc, elapsed_days);
                        ui.label(
                            semibold(current_utc.format("%-d %b %Y").to_string())
                                .size(24.0)
                                .strong(),
                        );
                        // Monospace, so the running clock doesn't shift sideways.
                        ui.monospace(current_utc.format("%H:%M:%S UTC").to_string());
                        ui.weak(format!("{elapsed_days:+.3} days from launch"));
                        if let Some((first, last)) = date_picker_range.kernel_coverage
                            && !(first..=last).contains(&current_utc.date_naive())
                        {
                            ui.small(format!(
                                "{} Outside the SPICE kernel's {first} to {last} coverage: \
                                 analytic orbits in use",
                                icon::WARNING
                            ));
                        }

                        let play_text = if simulation_state.paused {
                            format!("{} Play", icon::PLAY)
                        } else {
                            format!("{} Pause", icon::PAUSE)
                        };
                        let play_button =
                            egui::Button::new(semibold(play_text).color(ON_ACCENT)).fill(ACCENT);
                        if ui
                            .add_sized([ui.available_width(), 32.0], play_button)
                            .on_hover_text("Space")
                            .clicked()
                        {
                            simulation_state.paused = !simulation_state.paused;
                        }

                        let speed_label = ui.weak("Speed");
                        ui.columns_const(|columns: &mut [egui::Ui; SPEED_PRESETS.len()]| {
                            for (ui, (label, rate)) in columns.iter_mut().zip(SPEED_PRESETS) {
                                ui.spacing_mut().button_padding.x = 2.0;
                                let selected = simulation_state.simulation_rate == rate;
                                let button = egui::Button::selectable(
                                    selected,
                                    egui::RichText::new(label).small(),
                                )
                                .frame_when_inactive(true);
                                if ui.add_sized([ui.available_width(), 26.0], button).clicked() {
                                    simulation_state.simulation_rate = rate;
                                }
                            }
                        });
                        // The slider's value box takes what this leaves it.
                        ui.spacing_mut().slider_width = ui.available_width() - 84.0;
                        ui.add(
                            egui::Slider::new(
                                &mut simulation_state.simulation_rate,
                                MIN_SIMULATION_RATE_MULTIPLIER..=MAX_SIMULATION_RATE_MULTIPLIER,
                            )
                            .logarithmic(true)
                            .suffix("×"),
                        )
                        .labelled_by(speed_label.id);

                        ui.weak("Jump to date");
                        let max_day = days_in_month(
                            simulation_state.picker_year,
                            simulation_state.picker_month,
                        );
                        simulation_state.picker_day = simulation_state.picker_day.clamp(1, max_day);
                        let mut go_to_date = false;
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut simulation_state.picker_year)
                                    .range(
                                        date_picker_range.min.year()..=date_picker_range.max.year(),
                                    )
                                    .prefix("Y "),
                            );
                            ui.add(
                                egui::DragValue::new(&mut simulation_state.picker_month)
                                    .range(1..=12)
                                    .prefix("M "),
                            );
                            ui.add(
                                egui::DragValue::new(&mut simulation_state.picker_day)
                                    .range(1..=max_day)
                                    .prefix("D "),
                            );
                            go_to_date = ui
                                .add_sized(ui.available_size(), egui::Button::new("Go"))
                                .on_hover_text("Go to this date")
                                .clicked();
                        });
                        if go_to_date
                            && let Some(date) = NaiveDate::from_ymd_opt(
                                simulation_state.picker_year,
                                simulation_state.picker_month,
                                simulation_state.picker_day,
                            )
                        {
                            // The year range above leaves the first and last
                            // year partially outside the kernel's coverage;
                            // clamp the whole date and show where it landed.
                            let date = date.clamp(date_picker_range.min, date_picker_range.max);
                            simulation_state.picker_year = date.year();
                            simulation_state.picker_month = date.month();
                            simulation_state.picker_day = date.day();
                            simulation_state.elapsed_simulation_days =
                                elapsed_days_at_midnight(date, simulation_epoch.start_utc);
                            trails.clear();
                        }
                    });

                    // Always show this card so selecting/deselecting a body
                    // swaps its contents in place instead of shifting the layout.
                    let selected_body = simulation_state
                        .selected_body_index
                        .and_then(|index| Some((index, BODIES.get(index)?)));
                    let body_title = selected_body.map_or("Selected body", |(_, b)| b.display_name);
                    section(
                        ui,
                        "selected_body",
                        icon::PLANET,
                        body_title,
                        true,
                        None,
                        |ui| {
                            let Some((selected_index, spec)) = selected_body else {
                                ui.weak("Pick a target above to inspect it.");
                                return;
                            };
                            fact(ui, "Radius", format_radius(spec.physical_radius_km));
                            fact(ui, "Mass", format!("{:.3e} kg", spec.mass_kg));
                            if let Some(period_days) = spec.orbital_period_days {
                                let period = if period_days < 800.0 {
                                    format!("{period_days:.2} days")
                                } else {
                                    format!("{:.2} years", period_days / 365.256)
                                };
                                fact(ui, "Orbital period", period);
                            }
                            if let Some(sma_au) = spec.semi_major_axis_au {
                                fact(ui, "Semi-major axis", format!("{sma_au:.3} AU"));
                            }
                            if let Some(position) = body_runtime.positions.get(selected_index) {
                                let distance_au = position.length() / AU_TO_SCENE_UNITS;
                                fact(ui, "Distance from Sun", format!("{distance_au:.3} AU"));
                                fact(ui, "", format!("{:.3e} km", distance_au * KM_PER_AU));
                                // Light-travel time (one-way) from the Sun.
                                let light_minutes = distance_au * 499.004784 / 60.0;
                                fact(ui, "Light from Sun", format!("{light_minutes:.2} min"));
                            }
                        },
                    );

                    section(ui, "display", icon::EYE, "Display", true, None, |ui| {
                        toggle(ui, &mut render_settings.stars_enabled, "Starfield backdrop");
                        toggle(
                            ui,
                            &mut render_settings.atmosphere_enabled,
                            "Atmosphere halos",
                        );
                        toggle(ui, &mut render_settings.trails_enabled, "Orbital trails");
                        toggle(ui, &mut render_settings.rings_enabled, "Planetary rings");
                        toggle(ui, &mut render_settings.orbits_enabled, "Orbital paths");
                        toggle(ui, &mut render_settings.asteroids_enabled, "Asteroid belt");
                        toggle(ui, &mut render_settings.true_scale, "True-scale bodies")
                            .on_hover_text(
                                "Draw bodies at their real size, so moons sit at their real \
                                 distance in planet radii. Voyager 1 keeps its display size.",
                            );
                    });

                    section(
                        ui,
                        "camera",
                        icon::VIDEO_CAMERA,
                        "Camera & controls",
                        false,
                        None,
                        |ui| {
                            let camera_mode_label = match orbit_camera.mode {
                                CameraMode::Orbit => "Orbit",
                                CameraMode::Free => "Free fly",
                            };
                            ui.label(format!("Camera: {camera_mode_label}"));
                            ui.small(format!("Distance: {:.2}", orbit_camera.distance));
                            if ui
                                .button(format!(
                                    "{} Toggle free camera (F)",
                                    icon::NAVIGATION_ARROW
                                ))
                                .clicked()
                            {
                                toggle_camera_mode_impl(
                                    &mut orbit_camera,
                                    &mut simulation_state,
                                    &body_runtime,
                                    render_settings.true_scale,
                                );
                            }

                            ui.add_space(4.0);
                            if orbit_camera.mode == CameraMode::Free {
                                ui.weak("WASD: move, Q/E: down/up");
                                ui.weak("Drag: look around");
                                ui.weak("Shift: boost speed");
                                ui.weak("F: back to orbit camera");
                            } else {
                                ui.weak("Left or right drag: orbit");
                                ui.weak("Shift + left drag: pan");
                                ui.weak("Mouse wheel / trackpad scroll: zoom");
                                ui.weak("WASD: orbit, Q/E: zoom (keyboard)");
                                ui.weak("F: free camera");
                            }
                            ui.weak("Space: pause/unpause");
                            ui.weak("Up/Down: simulation speed");
                            ui.weak("Backspace: reset time/view");
                        },
                    );

                    // Diagnostics are demoted out of prime real estate, but the
                    // section auto-expands when there's something wrong to see.
                    // `default_open` is only honoured the first time the header
                    // is shown (egui then persists the open/closed state), and
                    // sync/texture failures arrive asynchronously *after* the
                    // first frame — so force the section open on the rising edge
                    // of `has_issues`. The user can still collapse it afterwards.
                    let has_issues =
                        !horizons_sync.failures.is_empty() || !texture_status.failed.is_empty();
                    let issues_just_appeared = has_issues && !*diagnostics_were_flagged;
                    *diagnostics_were_flagged = has_issues;
                    let diagnostics_icon = if has_issues {
                        icon::WARNING
                    } else {
                        icon::INFO
                    };
                    section(
                        ui,
                        "status_and_diagnostics",
                        diagnostics_icon,
                        "Status & diagnostics",
                        has_issues,
                        issues_just_appeared.then_some(true),
                        |ui| {
                            ui.small(format!("Ephemeris: {mode_text}"));
                            if let Some((first, last)) = date_picker_range.kernel_coverage {
                                ui.small(format!("SPICE kernel coverage: {first} to {last}"));
                            }
                            ui.small(format!(
                                "Distance scale: 1 AU = {AU_TO_SCENE_UNITS:.1} units"
                            ));
                            ui.small(&app_status.status_line);
                            ui.small(&horizons_sync.status_line);
                            let retry_in_progress = horizons_sync.task.is_some();
                            if ui
                                .add_enabled(
                                    !retry_in_progress,
                                    egui::Button::new(format!(
                                        "{} Retry Horizons Sync",
                                        icon::ARROW_CLOCKWISE
                                    )),
                                )
                                .clicked()
                            {
                                horizons_sync.retry_requested = true;
                                horizons_sync.retry_attempt = 0;
                                horizons_sync.next_retry_deadline_seconds = None;
                                horizons_sync.status_line =
                                    "Horizons sync retry requested".to_string();
                            }
                            if retry_in_progress {
                                ui.small("Horizons sync request in progress...");
                            } else if let Some(deadline) = horizons_sync.next_retry_deadline_seconds
                            {
                                let remaining = (deadline - time.elapsed_secs_f64()).max(0.0);
                                ui.small(format!("Automatic retry in {remaining:.1}s"));
                            }
                            for failure in horizons_sync.failures.iter().take(3) {
                                ui.small(format!("Horizons sync issue: {failure}"));
                            }
                            if horizons_sync.failures.len() > 3 {
                                ui.small(format!(
                                    "Horizons sync issue: ... and {} more",
                                    horizons_sync.failures.len() - 3
                                ));
                            }
                            ui.small(&texture_status.summary);
                            for failure in &texture_status.failed {
                                ui.small(format!("Texture load failed: {failure}"));
                            }
                        },
                    );
                });
        });

    Ok(())
}

/// Text in the panel font's semibold weight.
fn semibold(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text).variation("wght", 600.0)
}

/// A rounded card spanning the panel's width.
fn card(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(CARD_FILL)
        .corner_radius(10)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
}

/// A collapsible card. `id` keeps its open/closed state when the icon or title
/// changes; `force_open` overrides that state for this frame.
fn section(
    ui: &mut egui::Ui,
    id: &str,
    icon: &str,
    title: &str,
    default_open: bool,
    force_open: Option<bool>,
    contents: impl FnOnce(&mut egui::Ui),
) {
    card(ui, |ui| {
        egui::CollapsingHeader::new(semibold(format!("{icon}  {title}")))
            .id_salt(id)
            .default_open(default_open)
            .open(force_open)
            .show_unindented(ui, contents);
    });
}

/// One body fact: its name on the left, its value on the right.
fn fact(ui: &mut egui::Ui, name: &str, value: String) {
    ui.scope(|ui| {
        // Rows of plain text don't need a button's height.
        ui.spacing_mut().interact_size.y = 18.0;
        ui.horizontal(|ui| {
            ui.weak(name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(value)
            });
        });
    });
}

/// A full-width on/off row with a switch at its right end. Clicking anywhere on
/// the row flips it; screen readers get a checkbox.
fn toggle(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let size = egui::vec2(ui.available_width(), 24.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, *on, label)
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }

    let highlighted = response.hovered() || response.has_focus();
    let text_color = if highlighted {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let painter = ui.painter();
    painter.text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        text_color,
    );

    let track = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 17.0, rect.center().y),
        egui::vec2(32.0, 18.0),
    );
    // The track is an outline when off and filled when on, and the knob changes
    // side, so the state never rests on colour alone.
    let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
    let outline = if highlighted || *on {
        ACCENT
    } else {
        WIDGET_BORDER
    };
    painter.rect(
        track,
        9.0,
        CARD_FILL.lerp_to_gamma(ACCENT, how_on),
        egui::Stroke::new(1.5, outline),
        egui::StrokeKind::Inside,
    );
    let knob_x = egui::lerp((track.left() + 9.0)..=(track.right() - 9.0), how_on);
    painter.circle_filled(
        egui::pos2(knob_x, track.center().y),
        5.0,
        WIDGET_BORDER.lerp_to_gamma(ON_ACCENT, how_on),
    );
    if response.has_focus() {
        painter.rect_stroke(
            track.expand(3.0),
            12.0,
            egui::Stroke::new(1.0, ACCENT),
            egui::StrokeKind::Outside,
        );
    }
    response
}

/// The date the panel shows `elapsed_days` after launch, to the nearest
/// millisecond: cutting the fraction off would show midnight as the day before.
fn date_at(start_utc: DateTime<Utc>, elapsed_days: f64) -> DateTime<Utc> {
    start_utc + ChronoDuration::milliseconds((elapsed_days * 86_400_000.0).round() as i64)
}

/// Simulation time, in days from launch, at 00:00 UTC on `date`.
fn elapsed_days_at_midnight(date: NaiveDate, start_utc: DateTime<Utc>) -> f64 {
    let target = date.and_hms_opt(0, 0, 0).unwrap().and_utc();
    target.signed_duration_since(start_utc).num_milliseconds() as f64 / 86_400_000.0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    NaiveDate::from_ymd_opt(year, month, 1).map_or(31, |date| date.num_days_in_month().into())
}

/// Radius with a unit that suits its size: metres below a kilometre (Voyager's
/// 14 m bounding radius would otherwise read "0.01 km"), kilometres above.
fn format_radius(radius_km: f64) -> String {
    if radius_km < 1.0 {
        format!("{:.0} m", radius_km * 1_000.0)
    } else {
        format!("{} km", format_large(radius_km))
    }
}

fn format_large(value: f64) -> String {
    if value >= 10_000.0 {
        format!("{value:.0}")
    } else if value >= 100.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::format_radius;

    #[test]
    fn format_radius_uses_metres_below_a_kilometre() {
        assert_eq!(format_radius(0.014), "14 m");
        assert_eq!(format_radius(0.5), "500 m");
    }

    #[test]
    fn format_radius_keeps_kilometres_for_bodies() {
        assert_eq!(format_radius(1.0), "1.00 km");
        assert_eq!(format_radius(6_371.0), "6371.0 km");
        assert_eq!(format_radius(696_000.0), "696000 km");
    }

    #[test]
    fn jumping_to_a_date_shows_that_date() {
        use super::{date_at, elapsed_days_at_midnight};
        use chrono::{Duration, NaiveDate, TimeZone, Utc};

        let mut wrong = Vec::new();
        // Launch times through a day, each with a different millisecond part.
        for launch in 0..500_i64 {
            let start_utc = Utc.with_ymd_and_hms(2026, 12, 22, 0, 0, 0).unwrap()
                + Duration::milliseconds(launch * 172_799);
            for (year, month, day) in [(1900, 3, 1), (2000, 1, 1), (2030, 1, 1), (2100, 6, 15)] {
                let date = NaiveDate::from_ymd_opt(year, month, day).unwrap();
                let shown = date_at(start_utc, elapsed_days_at_midnight(date, start_utc));
                if shown.date_naive() != date {
                    wrong.push(format!("{date} from {start_utc} shows {shown}"));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} jumps land on the wrong day, e.g. {}",
            wrong.len(),
            wrong[0]
        );
    }
}
