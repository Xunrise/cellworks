//! The folder browser, drawn in the launcher card in place of the project
//! list and its preview pane: a path bar, the folders of the host's current
//! folder, and an aside for the selected one with the open action. The model
//! is [`crate::Browse`]; this module only draws it and reports clicks.

use super::*;
use crate::browse::{Browse, BrowseState};

/// The helper's version as the aside names it.
fn helper_name() -> String {
    format!("cellworks-remote {}", crate::HELPER_VERSION)
}

/// The path bar: Up, the path as crumbs, and on the right what the listing
/// holds, or that it is being read.
fn path_bar(ui: &mut egui::Ui, browse: &Browse, filter: &str) -> bool {
    let mono = jetbrains_mono(ui);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_HEIGHT),
        egui::Sense::hover(),
    );
    let id = egui::Id::new("cellworks-browse-bar");
    let can_up = matches!(browse.state(), BrowseState::Listed(listing)
        if listing.path.parent().is_some());

    let up_text = "← Up";
    let up = galley(
        ui,
        styled(
            up_text,
            12.0,
            mono.clone(),
            if can_up { CYAN } else { DIM_INK },
            0.0,
        ),
    );
    let up_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + ROW_PADDING - 6.0, rect.center().y - 12.0),
        egui::vec2(up.size().x + 12.0, 24.0),
    );
    let response = ui.interact(up_rect, id.with("up"), egui::Sense::click());
    labelled(&response, egui::WidgetType::Button, "Up");
    if can_up && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().rect_stroke(
        up_rect,
        0.0,
        egui::Stroke::new(1.0, if can_up { LINE_BRIGHT } else { LINE }),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        left_centred(up_rect, up_rect.left() + 6.0, &up),
        up,
        DIM_INK,
    );

    let crumbs = std::iter::once(browse.host().to_owned())
        .chain(
            std::path::Path::new(browse.path())
                .iter()
                .map(|part| part.to_string_lossy().into_owned()),
        )
        .collect::<Vec<_>>()
        .join(" › ");
    let right_text = match browse.state() {
        BrowseState::Reading => "reading…".to_owned(),
        BrowseState::Listed(_) => {
            let entries = browse.entries(filter);
            let repos = entries.iter().filter(|entry| entry.is_repository).count();
            format!(
                "{} folder{} · {} repo{}",
                entries.len(),
                if entries.len() == 1 { "" } else { "s" },
                repos,
                if repos == 1 { "" } else { "s" }
            )
        }
        BrowseState::Failed(_) => String::new(),
    };
    let right = galley(ui, styled(&right_text, 11.0, mono.clone(), DIM_INK, 0.0));
    let right_x = rect.right() - ROW_PADDING - right.size().x;
    if !right_text.is_empty() {
        text_at(
            ui,
            id.with("count"),
            left_centred(rect, right_x, &right),
            right,
            &right_text,
        );
    }
    let crumbs_galley = galley(
        ui,
        one_row(
            styled(&crumbs, 12.0, mono, INK, 0.0),
            right_x - up_rect.right() - 2.0 * COLUMN_GAP,
        ),
    );
    text_at(
        ui,
        id.with("path"),
        left_centred(rect, up_rect.right() + COLUMN_GAP, &crumbs_galley),
        crumbs_galley,
        &crumbs,
    );
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        egui::Stroke::new(1.0, LINE),
    );
    can_up && response.clicked()
}

/// A box in the list: a warn left bar, "▲" and an upper-case heading, then
/// `body`, then `lines` one under another.
fn warn_box(ui: &mut egui::Ui, heading: &str, body: &str, lines: &[(String, egui::Color32)]) {
    let padding = egui::vec2(14.0, 12.0);
    let width = ui.available_width() - 2.0 * ROW_PADDING;
    let heading_text = format!("▲ {}", heading.to_uppercase());
    let heading_galley = galley(
        ui,
        styled(&heading_text, 11.0, chakra_petch(ui), WARN_ORANGE, 0.16),
    );
    let mut body_job = styled(body, 12.0, egui::FontFamily::Proportional, INK, 0.0);
    body_job.wrap.max_width = width - 2.0 * padding.x - 3.0;
    body_job.sections[0].format.line_height = Some(18.0);
    let body_galley = galley(ui, body_job);
    let line_galleys: Vec<_> = lines
        .iter()
        .map(|(text, color)| galley(ui, styled(text, 12.0, jetbrains_mono(ui), *color, 0.0)))
        .collect();
    let lines_height: f32 = line_galleys.iter().map(|g| g.size().y + 4.0).sum();
    let height = 2.0 * padding.y
        + heading_galley.size().y
        + 4.0
        + body_galley.size().y
        + if lines.is_empty() {
            0.0
        } else {
            10.0 + lines_height
        };
    ui.add_space(HEADING_SPACE.0);
    let (outer, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let rect = egui::Rect::from_min_size(
        egui::pos2(outer.left() + ROW_PADDING, outer.top()),
        egui::vec2(width, height),
    );
    ui.painter().add(egui::Shape::convex_polygon(
        chamfer(rect, CTA_CUT, Corners::TopLeftBottomRight).to_vec(),
        WARN_ORANGE.gamma_multiply(0.08),
        egui::Stroke::new(1.0, WARN_ORANGE.gamma_multiply(0.35)),
    ));
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + CTA_CUT),
            egui::pos2(rect.left() + 3.0, rect.bottom()),
        ),
        0.0,
        WARN_ORANGE,
    );
    let id = egui::Id::new("cellworks-browse-warn");
    let left = rect.left() + 3.0 + padding.x;
    let mut y = rect.top() + padding.y;
    let heading_height = heading_galley.size().y;
    text_at(
        ui,
        id.with("heading"),
        egui::pos2(left, y),
        heading_galley,
        &heading_text,
    );
    y += heading_height + 4.0;
    let body_height = body_galley.size().y;
    text_at(ui, id.with("body"), egui::pos2(left, y), body_galley, body);
    y += body_height;
    if !lines.is_empty() {
        y += 10.0;
    }
    for (index, ((text, color), galley)) in lines.iter().zip(line_galleys).enumerate() {
        let height = galley.size().y;
        let response = ui.interact(
            egui::Rect::from_min_size(egui::pos2(left, y), galley.size()),
            id.with(("line", index)),
            egui::Sense::hover(),
        );
        labelled(&response, egui::WidgetType::Label, text);
        ui.painter().galley(egui::pos2(left, y), galley, *color);
        y += height + 4.0;
    }
}

/// The helper's progress as a checklist.
fn checklist(browse: &Browse) -> Vec<(String, egui::Color32)> {
    let setup = browse.setup();
    let platform = setup.and_then(|setup| setup.platform.as_deref());
    let running = setup.is_some_and(|setup| setup.running());
    let step_one = match (platform, running) {
        (Some(platform), _) => (format!("✓ host answers: {platform}"), OK_GREEN),
        (None, true) => ("▸ asking the host for its platform".to_owned(), CYAN),
        (None, false) => ("○ host answers".to_owned(), DIM_INK),
    };
    let kib = setup.and_then(|setup| setup.kib);
    let copied = setup.is_some_and(|setup| setup.copied);
    let step_two = match (kib, copied) {
        (Some(kib), true) => (
            format!("✓ copied {kib} KiB to ~/.local/bin/cellworks-remote"),
            OK_GREEN,
        ),
        (Some(kib), false) => (
            format!("▸ copying {kib} KiB to ~/.local/bin/cellworks-remote"),
            CYAN,
        ),
        (None, _) => (
            "○ copying to ~/.local/bin/cellworks-remote".to_owned(),
            DIM_INK,
        ),
    };
    let step_three = if copied {
        ("▸ checking it answers".to_owned(), CYAN)
    } else {
        ("○ checking it answers".to_owned(), DIM_INK)
    };
    let mut lines = vec![step_one, step_two, step_three];
    if let Some(failure) = setup.and_then(|setup| setup.failure.clone()) {
        lines.push((format!("✕ {failure}"), WARN_ORANGE));
    }
    lines
}

/// The browser's list: the path bar, then the folders, or what went wrong.
pub(super) fn list(ui: &mut egui::Ui, launcher: &mut Launcher) {
    let Some(browse) = launcher.browse().cloned() else {
        return;
    };
    let filter = launcher.search_text().to_owned();
    let host = browse.host().to_owned();
    let mono = jetbrains_mono(ui);
    let mut select = None;
    let mut enter = false;

    if path_bar(ui, &browse, &filter) {
        launcher.browse_up();
        return;
    }

    match browse.state() {
        BrowseState::Reading => {}
        BrowseState::Failed(error) => {
            use crate::remote::RemoteError;
            if browse.needs_helper() {
                let heading = match error {
                    RemoteError::HelperMissing => format!("helper not on {host}"),
                    _ => format!("helper out of date on {host}"),
                };
                let body = format!(
                    "Cellworks reads remote folders through a small helper, cellworks-remote. \
                     {}",
                    match error {
                        RemoteError::HelperMissing => format!("It is not installed on {host} yet."),
                        _ => format!("The one on {host} is too old."),
                    }
                );
                warn_box(ui, &heading, &body, &checklist(&browse));
            } else {
                let heading = match error {
                    RemoteError::Unreachable => format!("{host} unreachable"),
                    RemoteError::PathMissing => "folder missing".to_owned(),
                    _ => "remote error".to_owned(),
                };
                warn_box(ui, &heading, &error.to_string(), &[]);
            }
        }
        BrowseState::Listed(listing) => {
            let entries = browse.entries(&filter);
            if entries.is_empty() {
                list_message(
                    ui,
                    if filter.is_empty() {
                        "No folders here."
                    } else {
                        "No folder matches."
                    },
                );
            }
            for entry in entries {
                let kept = launcher.is_kept(&host, &listing.path.join(&entry.name));
                let is_selected = browse.selected() == Some(entry.name.as_str());
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ROW_HEIGHT),
                    egui::Sense::hover(),
                );
                let response = ui.interact(
                    rect,
                    egui::Id::new(("cellworks-browse-row", &host, &listing.path, &entry.name)),
                    egui::Sense::click(),
                );
                labelled(&response, egui::WidgetType::Label, &entry.name);
                if is_selected {
                    ui.ctx()
                        .accesskit_node_builder(response.id, |node| node.set_selected(true));
                    let shown = egui::Id::new("cellworks-browse-scrolled-to");
                    if ui.data(|data| data.get_temp::<String>(shown)).as_deref()
                        != Some(entry.name.as_str())
                    {
                        ui.data_mut(|data| data.insert_temp(shown, entry.name.clone()));
                        response.scroll_to_me(None);
                    }
                    ui.painter().rect_filled(rect, 0.0, YELLOW_SOFT);
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(
                            rect.min,
                            egui::pos2(rect.left() + 2.0, rect.bottom()),
                        ),
                        0.0,
                        YELLOW,
                    );
                } else if response.hovered() {
                    ui.painter()
                        .rect_filled(rect, 0.0, YELLOW_SOFT.gamma_multiply(0.7));
                }
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }

                let name_color = match (is_selected, entry.is_repository) {
                    (true, _) => YELLOW,
                    (false, true) => INK,
                    (false, false) => DIM_INK,
                };
                let (glyph, glyph_color) = if entry.is_repository {
                    ("◆", CYAN)
                } else {
                    ("▸", DIM_INK)
                };
                let glyph = galley(ui, styled(glyph, 12.0, mono.clone(), glyph_color, 0.0));
                let left = rect.left() + ROW_PADDING;
                ui.painter()
                    .galley(left_centred(rect, left, &glyph), glyph, glyph_color);
                let name = galley(
                    ui,
                    one_row(
                        name_job(&entry.name, &filter, name_color, &mono),
                        NAME_COLUMN + 60.0,
                    ),
                );
                ui.painter()
                    .galley(left_centred(rect, left + 20.0, &name), name, name_color);

                let kind_text = if entry.is_repository {
                    launcher.words().local_repo_kind
                } else {
                    "folder"
                };
                let kind = galley(ui, styled(kind_text, 12.0, mono.clone(), DIM_INK, 0.0));
                ui.painter().galley(
                    left_centred(rect, left + 20.0 + NAME_COLUMN + 60.0 + COLUMN_GAP, &kind),
                    kind,
                    DIM_INK,
                );
                let (hint, hint_color) = if kept {
                    ("✓ kept", OK_GREEN)
                } else if entry.is_repository {
                    ("", DIM_INK)
                } else {
                    ("→", DIM_INK)
                };
                if !hint.is_empty() {
                    let hint_galley = galley(ui, styled(hint, 12.0, mono.clone(), hint_color, 0.0));
                    let x = rect.right() - ROW_PADDING - hint_galley.size().x;
                    text_at(
                        ui,
                        response.id.with("hint"),
                        left_centred(rect, x, &hint_galley),
                        hint_galley,
                        hint,
                    );
                }

                if response.double_clicked() {
                    select = Some(entry.name.clone());
                    enter = true;
                } else if response.clicked() {
                    select = Some(entry.name.clone());
                }
            }
        }
    }
    if let Some(name) = select {
        launcher.browse_select(&name);
    }
    if enter {
        launcher.browse_enter();
    }
}

/// The aside's term rows, from `y` down; returns where they end.
fn terms(
    ui: &egui::Ui,
    id: egui::Id,
    inner: egui::Rect,
    mut y: f32,
    rows: &[(&str, String, egui::Color32)],
) -> f32 {
    let sans = chakra_petch(ui);
    let mono = jetbrains_mono(ui);
    for (term, value, color) in rows {
        let term_galley = galley(
            ui,
            styled(&term.to_uppercase(), 10.0, sans.clone(), DIM_INK, 0.14),
        );
        let value_galley = galley(
            ui,
            one_row(
                styled(value, 12.0, mono.clone(), *color, 0.0),
                inner.width() - TERM_COLUMN - COLUMN_GAP,
            ),
        );
        let height = value_galley.size().y.max(term_galley.size().y);
        let row = egui::Rect::from_min_size(
            egui::pos2(inner.left(), y),
            egui::vec2(inner.width(), height),
        );
        text_at(
            ui,
            id.with(term),
            left_centred(row, inner.left(), &term_galley),
            term_galley,
            term,
        );
        text_at(
            ui,
            id.with((term, "value")),
            left_centred(row, inner.left() + TERM_COLUMN + COLUMN_GAP, &value_galley),
            value_galley,
            value,
        );
        y += height + TERM_ROW_GAP;
    }
    y
}

/// An outline control with a key cap at its right, drawn like the sync
/// control but live; `None` when it was not clicked.
fn secondary(
    ui: &mut egui::Ui,
    id: egui::Id,
    rect: egui::Rect,
    label: &str,
    key: &str,
    enabled: bool,
) -> bool {
    let response = ui
        .scope(|ui| {
            if !enabled {
                ui.disable();
            }
            ui.interact(rect, id, egui::Sense::click())
        })
        .inner;
    labelled(&response, egui::WidgetType::Button, label);
    let hovered = enabled && response.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().add(egui::Shape::convex_polygon(
        chamfer(rect, CONTROL_CUT, Corners::TopLeftBottomRight).to_vec(),
        if hovered {
            YELLOW_SOFT.gamma_multiply(0.5)
        } else {
            egui::Color32::TRANSPARENT
        },
        egui::Stroke::new(1.0, if enabled { LINE_BRIGHT } else { LINE }),
    ));
    let color = if enabled { INK } else { DIM_INK };
    let text = galley(
        ui,
        styled(&label.to_uppercase(), 11.0, chakra_petch(ui), color, 0.12),
    );
    ui.painter()
        .galley(left_centred(rect, rect.left() + 14.0, &text), text, color);
    let key = galley(ui, styled(key, 11.0, jetbrains_mono(ui), DIM_INK, 0.0));
    let x = rect.right() - 14.0 - key.size().x - 10.0;
    key_cap(ui, x, rect.center().y, key);
    enabled && response.clicked()
}

/// The aside: the selected folder (or the folder shown) with what opening it
/// does, or the helper's setup when it is missing.
pub(super) fn aside(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    launcher: &mut Launcher,
    elapsed: f32,
    reduced: bool,
) -> Option<LauncherAction> {
    let browse = launcher.browse().cloned()?;
    let words = launcher.words();
    let host = browse.host().to_owned();
    let inner = rect.shrink(PREVIEW_PADDING);
    let sans = chakra_petch(ui);
    let id = egui::Id::new("cellworks-browse-aside");
    let helper = browse.needs_helper();
    let target = launcher.browse_target();

    let eyebrow_text = format!("{} on {}", words.project_singular, host).to_uppercase();
    let eyebrow = galley(ui, styled(&eyebrow_text, 11.0, sans.clone(), DIM_INK, 0.16));
    let mut y = inner.top() + eyebrow.size().y + 6.0;
    text_at(ui, id.with("eyebrow"), inner.min, eyebrow, &eyebrow_text);

    let name_text = if helper || target.is_none() {
        host.clone()
    } else {
        target
            .as_ref()
            .and_then(|(_, path)| path.file_name())
            .map_or_else(
                || "/".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            )
    };
    let name = galley(
        ui,
        one_row(
            styled(&name_text.to_uppercase(), 20.0, sans.clone(), INK, 0.06),
            inner.width(),
        ),
    );
    let name_height = name.size().y;
    text_at(
        ui,
        id.with("name"),
        egui::pos2(inner.left(), y),
        name,
        &name_text,
    );
    y += name_height + 6.0;

    let selected_repo = browse.selected().is_some_and(|selected| {
        browse
            .entries("")
            .iter()
            .any(|entry| entry.name == selected && entry.is_repository)
    });
    let kind_text = if helper {
        "helper missing".to_owned()
    } else if target.is_none() {
        "remote host".to_owned()
    } else if selected_repo {
        format!("{} · read-only over ssh", words.local_repo_kind)
    } else {
        words.branchless.to_owned()
    };
    let kind = galley(
        ui,
        one_row(
            styled(
                &kind_text,
                12.0,
                egui::FontFamily::Proportional,
                DIM_INK,
                0.0,
            ),
            inner.width(),
        ),
    );
    let kind_height = kind.size().y;
    text_at(
        ui,
        id.with("kind"),
        egui::pos2(inner.left(), y),
        kind,
        &kind_text,
    );
    y += kind_height + PREVIEW_GAP + 4.0;

    if helper {
        let size = browse
            .setup()
            .and_then(|setup| setup.kib)
            .map_or_else(|| "—".to_owned(), |kib| format!("{kib} KiB"));
        terms(
            ui,
            id,
            inner,
            y,
            &[
                ("Helper", helper_name(), INK),
                ("Into", "~/.local/bin".to_owned(), INK),
                ("Size", size, INK),
            ],
        );
    } else if let Some((_, path)) = &target {
        let kept = launcher.is_kept(&host, path);
        let (kept_text, kept_color) = if kept {
            ("✓ kept".to_owned(), OK_GREEN)
        } else {
            (format!("added to {host} on open"), INK)
        };
        terms(
            ui,
            id,
            inner,
            y,
            &[
                ("Path", path.display().to_string(), INK),
                ("Host", "● connected".to_owned(), OK_GREEN),
                ("Kept", kept_text, kept_color),
            ],
        );
    } else {
        terms(
            ui,
            id,
            inner,
            y,
            &[("Host", "● connected".to_owned(), OK_GREEN)],
        );
    }

    let secondary_rect = egui::Rect::from_min_max(
        egui::pos2(inner.left(), inner.bottom() - SYNC_HEIGHT),
        inner.max,
    );
    let cta = egui::Rect::from_min_size(
        egui::pos2(
            inner.left(),
            secondary_rect.top() - PREVIEW_GAP - CTA_HEIGHT,
        ),
        egui::vec2(inner.width(), CTA_HEIGHT),
    );

    let mut action = None;
    if helper {
        let can = !browse.setup().is_some_and(|setup| setup.running());
        let response = cta_button(
            ui,
            id.with("cta"),
            cta,
            can,
            "Set up helper",
            &format!("Install on {host} over ssh"),
            "Set up helper",
            elapsed,
            reduced,
        );
        if response.clicked() {
            launcher.browse_setup();
        }
        if secondary(
            ui,
            id.with("secondary"),
            secondary_rect,
            "Back to list",
            "Esc",
            true,
        ) {
            launcher.leave_browse();
        }
    } else {
        let subtitle = target.as_ref().map(|_| {
            format!(
                "{} {name_text} over ssh",
                if words.open_subtitle.is_empty() {
                    "Read"
                } else {
                    words.open_subtitle
                }
            )
        });
        let response = cta_button(
            ui,
            id.with("cta"),
            cta,
            target.is_some(),
            words.open_action,
            subtitle.as_deref().unwrap_or(""),
            words.open_action,
            elapsed,
            reduced,
        );
        if response.clicked()
            && let Some((host, path)) = target
        {
            action = Some(LauncherAction::OpenRemote { host, path });
        }
        if secondary(
            ui,
            id.with("secondary"),
            secondary_rect,
            "Enter folder →",
            "→",
            browse.selected().is_some(),
        ) {
            launcher.browse_enter();
        }
    }
    action
}
