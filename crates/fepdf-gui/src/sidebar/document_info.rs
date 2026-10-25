use crate::app::theme::colors;
use crate::locale::LocaleManager;
use crate::worker::WorkerRequest;
use std::sync::mpsc::Sender;

#[expect(
    clippy::too_many_arguments,
    reason = "a panel entry point takes the application state it shows, once per frame"
)]
#[expect(clippy::too_many_lines, reason = "gui: document info properties rendering")]
pub fn show_document_info(
    ui: &mut egui::Ui,
    tx_worker: &Sender<WorkerRequest>,
    pdf_name: &Option<String>,
    total_pages: usize,
    metadata: &Option<fepdf::MetadataInfo>,
    file_size: Option<usize>,
    pdf_version: &Option<String>,
    security_method: &Option<String>,
    permissions: Option<i32>,
    page_sizes: &[(f64, f64)],
    fonts: &[fepdf::FontSummary],
    layers: &[fepdf::LayerRow],
    decisions: &[fepdf::Decision],
    locale_mgr: &LocaleManager,
    active_lang: &str,
) {
    fn format_pdf_date(date_str: &str) -> String {
        if let Some(clean) = date_str.strip_prefix("D:")
            && clean.len() >= 14
        {
            let year = &clean[0..4];
            let month = &clean[4..6];
            let day = &clean[6..8];
            let hour = &clean[8..10];
            let min = &clean[10..12];
            let sec = &clean[12..14];
            return format!("{year}/{month}/{day} {hour}:{min}:{sec}");
        }
        date_str.to_string()
    }

    let format_file_size = |total: usize| -> String {
        fn format_num(n: usize) -> String {
            let s = n.to_string();
            let mut result = String::new();
            let len = s.len();
            for (i, c) in s.chars().enumerate() {
                result.push(c);
                if (len - i - 1).is_multiple_of(3) && i != len - 1 {
                    result.push(',');
                }
            }
            result
        }

        // **The locale, not an `if active_lang == "ja"`.** Two of these branched on the
        // language in the source, which is the mechanism `LocaleManager` exists to
        // replace: a third language reaches them through the JSON and never through here.
        //
        // The two bindings are `total` and `scaled` rather than `bytes` and `size`
        // because `{bytes}` and `{size}` are what a translator reads in the JSON, and
        // clippy takes a placeholder that names a binding in scope for a formatting
        // argument someone forgot to interpolate.
        let (key, scaled) = if total >= 1_048_576 {
            ("info_size_mb", format!("{:.2}", total as f64 / 1_048_576.0))
        } else if total >= 1024 {
            ("info_size_kb", format!("{:.2}", total as f64 / 1024.0))
        } else {
            ("info_size_bytes", String::new())
        };
        locale_mgr
            .tr(active_lang, key)
            .replace("{size}", &scaled)
            .replace("{bytes}", &format_num(total))
    };

    let format_page_size = |w: f64, h: f64| -> String {
        let w_mm = w * 25.4 / 72.0;
        let h_mm = h * 25.4 / 72.0;

        let is_a4 = (w_mm - 210.0).abs() < 2.0 && (h_mm - 297.0).abs() < 2.0;
        let is_a4_landscape = (w_mm - 297.0).abs() < 2.0 && (h_mm - 210.0).abs() < 2.0;
        let is_letter = (w_mm - 215.9).abs() < 2.0 && (h_mm - 279.4).abs() < 2.0;
        let is_letter_landscape = (w_mm - 279.4).abs() < 2.0 && (h_mm - 215.9).abs() < 2.0;

        let format_name = if is_a4 {
            " (A4)"
        } else if is_a4_landscape {
            &locale_mgr.tr(active_lang, "info_a4_landscape")
        } else if is_letter {
            " (Letter)"
        } else if is_letter_landscape {
            &locale_mgr.tr(active_lang, "info_letter_landscape")
        } else {
            ""
        };

        format!("{w_mm:.1} x {h_mm:.1} mm{format_name}")
    };

    ui.vertical(|ui| {
        ui.label(
            egui::RichText::new(locale_mgr.tr(active_lang, "info_title"))
                .strong()
                .size(crate::app::theme::text::HEAD),
        );
        egui::ScrollArea::vertical().id_salt("doc_info_scroll").show(ui, |ui| {
            let render_row = |ui: &mut egui::Ui, key: &str, val: &str, is_val_strong: bool| {
                ui.label(egui::RichText::new(key).weak());
                let text = egui::RichText::new(val);
                let text = if is_val_strong { text.strong() } else { text };
                ui.add(egui::Label::new(text).truncate());
                ui.add_space(crate::app::theme::space::ITEM);
            };

            // 1. 概要 (Description)
            egui::CollapsingHeader::new(
                egui::RichText::new(locale_mgr.tr(active_lang, "info_summary"))
                    .strong()
                    .size(crate::app::theme::text::BODY),
            )
            .default_open(true)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    let filename_key = locale_mgr.tr(active_lang, "info_filename");
                    let filename_val_fallback;
                    let filename_val = match pdf_name.as_deref() {
                        Some(name) => name,
                        None => {
                            filename_val_fallback = "-".to_string();
                            &filename_val_fallback
                        }
                    };
                    render_row(ui, &filename_key, filename_val, true);

                    // `render_row` takes `&str`, so these borrow from the metadata
                    // rather than copying it out field by field.
                    const EMPTY: &str = "-";
                    let field = |pick: fn(&fepdf::MetadataInfo) -> Option<&String>| {
                        metadata.as_ref().and_then(pick).map_or(EMPTY, String::as_str)
                    };
                    let title = field(|m| m.title.as_ref());
                    let author = field(|m| m.author.as_ref());
                    let subject = field(|m| m.subject.as_ref());
                    let keywords = field(|m| m.keywords.as_ref());
                    let creator = field(|m| m.creator.as_ref());
                    let producer = field(|m| m.producer.as_ref());
                    // Dates are reformatted, so these do own their string.
                    let created = metadata
                        .as_ref()
                        .and_then(|m| m.creation_date.as_ref().map(|d| format_pdf_date(d)));
                    let created = created.as_deref().unwrap_or(EMPTY);
                    let modified = metadata
                        .as_ref()
                        .and_then(|m| m.mod_date.as_ref().map(|d| format_pdf_date(d)));
                    let modified = modified.as_deref().unwrap_or(EMPTY);

                    render_row(ui, &locale_mgr.tr(active_lang, "info_doc_title"), title, true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_author"), author, true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_subject"), subject, true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_keywords"), keywords, true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_created"), created, true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_modified"), modified, true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_application"), creator, true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_producer"), producer, true);
                });
            });

            ui.add_space(crate::app::theme::space::GROUP);
            ui.separator();
            ui.add_space(crate::app::theme::space::GROUP);

            // 2. ファイル仕様 (File Specification)
            egui::CollapsingHeader::new(
                egui::RichText::new(locale_mgr.tr(active_lang, "info_file_spec"))
                    .strong()
                    .size(crate::app::theme::text::BODY),
            )
            .default_open(true)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    let ver = if pdf_name.is_none() {
                        "-"
                    } else {
                        pdf_version.as_deref().unwrap_or("1.7")
                    };
                    render_row(ui, &locale_mgr.tr(active_lang, "info_pdf_version"), ver, true);

                    let size_str =
                        file_size.map_or_else(|| "-".to_string(), |s| format_file_size(s));
                    render_row(ui, &locale_mgr.tr(active_lang, "info_file_size"), &size_str, true);

                    let count_str =
                        if pdf_name.is_none() { "-".to_string() } else { total_pages.to_string() };
                    render_row(
                        ui,
                        &locale_mgr.tr(active_lang, "info_page_count"),
                        &count_str,
                        true,
                    );

                    let page_size_str = if let Some(first_size) = page_sizes.first() {
                        let formatted = format_page_size(first_size.0, first_size.1);
                        if page_sizes.len() > 1 {
                            format!(
                                "{} ({})",
                                formatted,
                                locale_mgr.tr(active_lang, "info_other_sizes")
                            )
                        } else {
                            formatted
                        }
                    } else {
                        "-".to_string()
                    };
                    render_row(
                        ui,
                        &locale_mgr.tr(active_lang, "info_page_size"),
                        &page_size_str,
                        true,
                    );
                });
            });

            ui.add_space(crate::app::theme::space::GROUP);
            ui.separator();
            ui.add_space(crate::app::theme::space::GROUP);

            // 3. セキュリティと制限事項 (Security & Restrictions)
            egui::CollapsingHeader::new(
                egui::RichText::new(locale_mgr.tr(active_lang, "info_security"))
                    .strong()
                    .size(crate::app::theme::text::BODY),
            )
            .default_open(true)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    let method_fallback;
                    let method = match security_method.as_deref() {
                        Some(m) => m,
                        None => {
                            if pdf_name.is_none() {
                                "-"
                            } else {
                                method_fallback = locale_mgr.tr(active_lang, "info_sec_none");
                                &method_fallback
                            }
                        }
                    };
                    render_row(
                        ui,
                        &locale_mgr.tr(active_lang, "info_security_method"),
                        method,
                        true,
                    );

                    // Permissions bits helper
                    let has_perm = |bit: i32| -> String {
                        if pdf_name.is_none() {
                            "-".to_string()
                        } else if let Some(p) = permissions {
                            if (p & bit) != 0 {
                                locale_mgr.tr(active_lang, "info_perm_allowed")
                            } else {
                                locale_mgr.tr(active_lang, "info_perm_not_allowed")
                            }
                        } else {
                            locale_mgr.tr(active_lang, "info_perm_allowed")
                        }
                    };

                    render_row(ui, &locale_mgr.tr(active_lang, "info_print"), &has_perm(4), true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_modify"), &has_perm(8), true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_copy"), &has_perm(16), true);
                    render_row(
                        ui,
                        &locale_mgr.tr(active_lang, "info_accessibility_copy"),
                        &has_perm(512),
                        true,
                    );
                    render_row(
                        ui,
                        &locale_mgr.tr(active_lang, "info_extract"),
                        &has_perm(16),
                        true,
                    );
                    render_row(
                        ui,
                        &locale_mgr.tr(active_lang, "info_annotation"),
                        &has_perm(32),
                        true,
                    );
                    render_row(ui, &locale_mgr.tr(active_lang, "info_form"), &has_perm(256), true);
                    render_row(ui, &locale_mgr.tr(active_lang, "info_sign"), &has_perm(256), true);
                    render_row(
                        ui,
                        &locale_mgr.tr(active_lang, "info_assembly"),
                        &has_perm(1024),
                        true,
                    );
                });
            });

            ui.add_space(crate::app::theme::space::GROUP);
            ui.separator();
            ui.add_space(crate::app::theme::space::GROUP);

            // 4. フォント情報 (Fonts)
            let fonts_title = locale_mgr
                .tr(active_lang, "info_fonts_in_use")
                .replace("{}", &fonts.len().to_string());
            egui::CollapsingHeader::new(
                egui::RichText::new(fonts_title).strong().size(crate::app::theme::text::BODY),
            )
            .default_open(false)
            .show(ui, |ui| {
                if fonts.is_empty() {
                    ui.label(
                        egui::RichText::new(locale_mgr.tr(active_lang, "info_no_fonts")).weak(),
                    );
                } else {
                    for font in fonts {
                        ui.vertical(|ui| {
                            let embed_status = if font.is_embedded {
                                if font.is_subset {
                                    locale_mgr.tr(active_lang, "info_font_embedded_subset")
                                } else {
                                    locale_mgr.tr(active_lang, "info_font_embedded")
                                }
                            } else {
                                String::new()
                            };
                            let label_text = format!("🔠 {}{}", font.name, embed_status);
                            ui.add(
                                egui::Label::new(egui::RichText::new(label_text).strong())
                                    .truncate(),
                            );
                            ui.indent("font_details", |ui| {
                                let type_text = locale_mgr
                                    .tr(active_lang, "info_font_type")
                                    .replace("{}", &font.font_type);
                                ui.add(
                                    egui::Label::new(egui::RichText::new(type_text).weak())
                                        .truncate(),
                                );
                                let enc_text = locale_mgr
                                    .tr(active_lang, "info_font_encoding")
                                    .replace("{}", &font.encoding);
                                ui.add(
                                    egui::Label::new(egui::RichText::new(enc_text).weak())
                                        .truncate(),
                                );
                            });
                            ui.add_space(crate::app::theme::space::ITEM);
                        });
                    }
                }
            });

            ui.add_space(crate::app::theme::space::GROUP);
            ui.separator();
            ui.add_space(crate::app::theme::space::GROUP);

            // 5. 規格適合・判定ログ (Conformance & Reading Decisions - ISO 32000-2 6.3.2.3)
            render_decisions_section(ui, decisions, locale_mgr, active_lang);

            if !layers.is_empty() {
                ui.add_space(crate::app::theme::space::GROUP);
                ui.separator();
                ui.add_space(crate::app::theme::space::GROUP);

                // 6. レイヤー (Optional Content Groups - ISO 32000-2 8.11)
                let layers_title =
                    format!("{} ({})", locale_mgr.tr(active_lang, "tab_layers"), layers.len());
                egui::CollapsingHeader::new(
                    egui::RichText::new(layers_title).strong().size(crate::app::theme::text::BODY),
                )
                .default_open(true)
                .show(ui, |ui| {
                    super::layers::show_rows(ui, layers, tx_worker, locale_mgr, active_lang);
                });
            }
        });
    });
}

fn render_decision_filter_tabs(
    ui: &mut egui::Ui,
    decisions: &[fepdf::Decision],
    current_filter: &mut usize,
    locale_mgr: &LocaleManager,
    active_lang: &str,
) {
    let ambiguities_count =
        decisions.iter().filter(|d| matches!(d.severity, fepdf::Severity::Ambiguity)).count();
    let repaired_count =
        decisions.iter().filter(|d| matches!(d.severity, fepdf::Severity::Repaired)).count();
    let violations_count =
        decisions.iter().filter(|d| matches!(d.severity, fepdf::Severity::Violation)).count();

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let tabs = [
            ("decisions_all", decisions.len()),
            ("decisions_ambiguity", ambiguities_count),
            ("decisions_repaired", repaired_count),
            ("decisions_violation", violations_count),
        ];
        for (n, (key, count)) in tabs.into_iter().enumerate() {
            let label = locale_mgr.tr(active_lang, key).replace("{}", &count.to_string());
            if ui.selectable_label(*current_filter == n, label).clicked() {
                *current_filter = n;
            }
        }
    });
}

fn render_decision_card(
    ui: &mut egui::Ui,
    decision: &fepdf::Decision,
    locale_mgr: &LocaleManager,
    active_lang: &str,
) {
    ui.group(|ui| {
        // **`Repaired` is the warning and `Ambiguity` is the note, which is the way
        // round these were not.** An ambiguity is the standard permitting two readings
        // and the engine picking one — worth knowing. A repair is the engine having
        // *changed* the input to make it work, which is worth checking.
        let (badge_key, colour) = match decision.severity {
            fepdf::Severity::Ambiguity => ("badge_ambiguity", colors::note::INFO),
            fepdf::Severity::Repaired => ("badge_repaired", colors::note::WARN),
            fepdf::Severity::Violation => ("badge_violation", colors::note::FAIL),
        };
        let badge_text = locale_mgr.tr(active_lang, badge_key);
        let (bg_col, text_col) = (colors::tint(colour, 20), colour);

        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(52.0, 18.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, crate::app::theme::radius::CONTROL, bg_col);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                badge_text,
                egui::FontId::proportional(crate::app::theme::text::SMALL),
                text_col,
            );

            let clause_tag = if decision.clause.is_empty() {
                "[ISO 32000-2]".to_string()
            } else {
                format!("[§{}]", decision.clause)
            };
            ui.label(egui::RichText::new(clause_tag).strong().size(crate::app::theme::text::BODY));
        });

        ui.add_space(crate::app::theme::space::ITEM);
        ui.label(egui::RichText::new(&decision.found).size(crate::app::theme::text::BODY));
        ui.add_space(crate::app::theme::space::ITEM);
        ui.label(
            egui::RichText::new(format!("→ {}", decision.action))
                .weak()
                .size(crate::app::theme::text::SMALL),
        );
    });
    ui.add_space(crate::app::theme::space::ITEM);
}

fn render_decisions_list(
    ui: &mut egui::Ui,
    decisions: &[fepdf::Decision],
    current_filter: usize,
    search_query: &str,
    locale_mgr: &LocaleManager,
    active_lang: &str,
) {
    let query_lower = search_query.to_lowercase();
    let filtered: Vec<&fepdf::Decision> = decisions
        .iter()
        .filter(|d| match current_filter {
            1 => matches!(d.severity, fepdf::Severity::Ambiguity),
            2 => matches!(d.severity, fepdf::Severity::Repaired),
            3 => matches!(d.severity, fepdf::Severity::Violation),
            _ => true,
        })
        .filter(|d| {
            query_lower.is_empty()
                || d.clause.to_lowercase().contains(&query_lower)
                || d.found.to_lowercase().contains(&query_lower)
                || d.action.to_lowercase().contains(&query_lower)
        })
        .collect();

    if filtered.is_empty() {
        ui.label(egui::RichText::new(locale_mgr.tr(active_lang, "decisions_none")).weak());
    } else {
        for decision in filtered {
            render_decision_card(ui, decision, locale_mgr, active_lang);
        }
    }
}

/// The field that filters the decisions by clause or by what they say.
fn render_decision_search(
    ui: &mut egui::Ui,
    search_query: &mut String,
    locale_mgr: &LocaleManager,
    active_lang: &str,
) {
    ui.add_space(crate::app::theme::space::ITEM);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(crate::app::icons::glyph::SEARCH)
                .family(crate::app::theme::icon_family())
                .color(colors::steel::MUTED),
        );
        let width = ui.available_width() - crate::app::theme::space::SECTION;
        ui.add(
            egui::TextEdit::singleline(search_query)
                .hint_text(locale_mgr.tr(active_lang, "decisions_search_hint"))
                .desired_width(width),
        );
    });
}

fn render_decisions_section(
    ui: &mut egui::Ui,
    decisions: &[fepdf::Decision],
    locale_mgr: &LocaleManager,
    active_lang: &str,
) {
    let title =
        locale_mgr.tr(active_lang, "info_decisions").replace("{}", &decisions.len().to_string());
    egui::CollapsingHeader::new(
        egui::RichText::new(title).strong().size(crate::app::theme::text::BODY),
    )
    .default_open(!decisions.is_empty())
    .show(ui, |ui| {
        if decisions.is_empty() {
            ui.label(egui::RichText::new(locale_mgr.tr(active_lang, "info_no_decisions")).weak());
            return;
        }

        let id_filter = ui.make_persistent_id("decision_severity_filter");
        let mut current_filter: usize =
            ui.data_mut(|d| *d.get_temp_mut_or_default::<usize>(id_filter));
        let id_search = ui.make_persistent_id("decision_search_query");
        let mut search_query: String =
            ui.data_mut(|d| d.get_temp_mut_or_default::<String>(id_search).clone());

        render_decision_filter_tabs(ui, decisions, &mut current_filter, locale_mgr, active_lang);
        ui.data_mut(|d| *d.get_temp_mut_or_default(id_filter) = current_filter);

        render_decision_search(ui, &mut search_query, locale_mgr, active_lang);
        ui.data_mut(|d| {
            d.get_temp_mut_or_default::<String>(id_search).clone_from(&search_query);
        });
        ui.add_space(crate::app::theme::space::GROUP);

        render_decisions_list(
            ui,
            decisions,
            current_filter,
            &search_query,
            locale_mgr,
            active_lang,
        );
    });
}
