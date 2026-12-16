use crate::models::{
    AppSettings, ClassificationResult, EvidenceSignal, FocusState, OcrAnalysis, Rule,
    TopicCategory, VisualMetrics, WindowInfo,
};

/// Classifies the entire visible screen across all unoccluded visible windows on the active monitor.
///
/// Combination priority (general & user-driven):
/// - AFK (>= idle timeout with no mouse input) -> Idle (AFK)
/// - StudyPulse dashboard tabs are ignored whenever another real window is visible
/// - distracted + studying = distracted
/// - distracted + neutral  = distracted
/// - studying   + neutral  = studying
/// - neutral    + neutral  = neutral
/// - During Pomodoro rest breaks, distracted -> neutral (Rest Break)
///
/// Returns the deciding window (e.g. the distracting app/tab when Distracted, or the studying
/// window when Studying) alongside the combined `ClassificationResult`.
pub fn classify_screen(
    fg: &WindowInfo,
    visible_windows: &[WindowInfo],
    ocr: &OcrAnalysis,
    visual: &VisualMetrics,
    rules: &[Rule],
    settings: &AppSettings,
    server_port: u16,
    pomodoro_is_rest: bool,
) -> (WindowInfo, ClassificationResult) {
    // 1. AFK check applies screen-wide
    if fg.idle_secs >= settings.idle_timeout_secs {
        let res = classify_activity(fg, ocr, visual, rules, settings, server_port, pomodoro_is_rest);
        return (fg.clone(), res);
    }

    // 2. Gather real visible windows (excluding our own StudyPulse dashboard tab if other windows exist)
    let candidates: Vec<&WindowInfo> = if visible_windows.is_empty() {
        vec![fg]
    } else {
        visible_windows.iter().collect()
    };

    let non_dashboard: Vec<&WindowInfo> = candidates
        .iter()
        .copied()
        .filter(|w| {
            !is_self_dashboard(
                &w.window_title.to_lowercase(),
                w.url_domain.as_deref().unwrap_or(""),
                w.url_full.as_deref(),
                server_port,
            )
        })
        .collect();

    if non_dashboard.is_empty() {
        let res = classify_activity(fg, ocr, visual, rules, settings, server_port, pomodoro_is_rest);
        return (fg.clone(), res);
    }

    // 3. Evaluate each visible window:
    //    - First check each window's own app/domain/title/user-rule signals (without fullscreen OCR
    //      leaking study text onto a distracting window!)
    //    - Also evaluate the full-screen OCR + CV content for non-distracting windows
    let empty_ocr = OcrAnalysis::default();
    let empty_vis = VisualMetrics::default();

    let mut best_distracted: Option<(WindowInfo, ClassificationResult)> = None;
    let mut best_studying: Option<(WindowInfo, ClassificationResult)> = None;
    let mut best_neutral: Option<(WindowInfo, ClassificationResult)> = None;

    for w in &non_dashboard {
        // Check window's own identity & user rules first (distracted rules/apps must NEVER be masked by OCR from another half of the screen!)
        let own_res = classify_activity(w, &empty_ocr, &empty_vis, rules, settings, server_port, false);
        if own_res.state == FocusState::Distracted {
            if best_distracted
                .as_ref()
                .map(|(_, cur)| own_res.confidence > cur.confidence)
                .unwrap_or(true)
            {
                best_distracted = Some(((*w).clone(), own_res));
            }
            continue;
        }

        // Not inherently distracted — inspect with full-screen OCR + CV!
        let full_res = classify_activity(w, ocr, visual, rules, settings, server_port, false);
        match full_res.state {
            FocusState::Distracted => {
                if best_distracted
                    .as_ref()
                    .map(|(_, cur)| full_res.confidence > cur.confidence)
                    .unwrap_or(true)
                {
                    best_distracted = Some(((*w).clone(), full_res));
                }
            }
            FocusState::Studying => {
                if best_studying
                    .as_ref()
                    .map(|(_, cur)| full_res.study_score > cur.study_score)
                    .unwrap_or(true)
                {
                    best_studying = Some(((*w).clone(), full_res));
                }
            }
            _ => {
                let is_fg = w.hwnd == fg.hwnd;
                if best_neutral.is_none() || is_fg {
                    best_neutral = Some(((*w).clone(), full_res));
                }
            }
        }
    }

    // 4. Combine with strict priority: Distracted > Studying > Neutral
    //    Then apply Pomodoro Rest Break rule (distracted -> neutral) after combining!
    if let Some((dw, mut dres)) = best_distracted {
        if pomodoro_is_rest {
            dres = neutralize_for_rest(dres);
        } else if non_dashboard.len() > 1 && dw.hwnd != fg.hwnd {
            dres.summary = format!(
                "Distracted — {} visible on screen",
                dw.url_domain.as_deref().unwrap_or(&dw.process_name)
            );
        }
        dres.ocr_preview = ocr.preview.clone();
        dres.ocr_word_count = ocr.word_count;
        dres.ocr_ms = ocr.ocr_ms;
        dres.visual = visual.clone();
        return (dw, dres);
    }

    if let Some((sw, sres)) = best_studying {
        return (sw, sres);
    }

    best_neutral.unwrap_or_else(|| {
        let res = classify_activity(fg, ocr, visual, rules, settings, server_port, pomodoro_is_rest);
        (fg.clone(), res)
    })
}

fn neutralize_for_rest(mut res: ClassificationResult) -> ClassificationResult {
    res.state = FocusState::Neutral;
    res.category = TopicCategory::BrowserOther;
    res.category_label = "Rest Break".into();
    res.summary = "Rest break — distractions counted as neutral".into();
    res.signals.insert(
        0,
        EvidenceSignal {
            source: "pomodoro".into(),
            label: "Pomodoro rest break — distractions count as neutral".into(),
            impact: 0.0,
        },
    );
    res
}

pub fn classify_activity(
    window: &WindowInfo,
    ocr: &OcrAnalysis,
    visual: &VisualMetrics,
    rules: &[Rule],
    settings: &AppSettings,
    server_port: u16,
    pomodoro_is_rest: bool,
) -> ClassificationResult {
    let proc_l = window.process_name.to_lowercase();
    let path_exe_l = window.process_path.to_lowercase();
    let title_l = window.clean_title.to_lowercase();
    let full_title_l = window.window_title.to_lowercase();
    let domain_l = window
        .url_domain
        .as_deref()
        .unwrap_or("")
        .to_lowercase();
    let path_l = window.url_path.as_deref().unwrap_or("").to_lowercase();
    let ocr_l = ocr.text.to_lowercase();

    // 1. Check if user is viewing our own StudyPulse web dashboard tab
    if is_self_dashboard(&full_title_l, &domain_l, window.url_full.as_deref(), server_port) {
        return ClassificationResult {
            state: FocusState::Neutral,
            category: TopicCategory::TrackerUi,
            category_label: TopicCategory::TrackerUi.display_name().into(),
            confidence: 100,
            study_score: 0.0,
            distract_score: 0.0,
            summary: "Viewing StudyPulse dashboard (excluded from focus penalty)".into(),
            signals: vec![EvidenceSignal {
                source: "app".into(),
                label: "StudyPulse Dashboard tab".into(),
                impact: 0.0,
            }],
            ocr_preview: String::new(),
            ocr_word_count: 0,
            ocr_ms: 0,
            visual: visual.clone(),
            reused_cache: true,
        };
    }

    // 2. AFK check: more than idle_timeout_secs (default 4 min) with no mouse input = AFK
    if window.idle_secs >= settings.idle_timeout_secs {
        return ClassificationResult {
            state: FocusState::Idle,
            category: TopicCategory::SystemIdle,
            category_label: "AFK".into(),
            confidence: 99,
            study_score: 0.0,
            distract_score: 0.0,
            summary: format!(
                "AFK — no mouse input for {}m {}s",
                window.idle_secs / 60,
                window.idle_secs % 60
            ),
            signals: vec![EvidenceSignal {
                source: "idle".into(),
                label: format!(
                    "No mouse input for {}m {}s (AFK after {}m)",
                    window.idle_secs / 60,
                    window.idle_secs % 60,
                    settings.idle_timeout_secs / 60
                ),
                impact: 0.0,
            }],
            ocr_preview: String::new(),
            ocr_word_count: 0,
            ocr_ms: 0,
            visual: visual.clone(),
            reused_cache: true,
        };
    }

    // 3. Check user pinned rules
    let matched_rule = match_user_rule(rules, &proc_l, &domain_l, &title_l, &ocr_l);

    if let Some(rule) = matched_rule {
        let effective_state = if pomodoro_is_rest && rule.forced_state == FocusState::Distracted {
            FocusState::Neutral
        } else {
            rule.forced_state
        };
        let cat = rule.forced_category.unwrap_or_else(|| match effective_state {
            FocusState::Studying => TopicCategory::NotesReading,
            FocusState::Distracted => TopicCategory::SocialGaming,
            FocusState::Neutral => TopicCategory::BrowserOther,
            FocusState::Idle => TopicCategory::SystemIdle,
        });
        let impact = match effective_state {
            FocusState::Studying => 5.0,
            FocusState::Distracted => -5.0,
            _ => 0.0,
        };
        let summary = if pomodoro_is_rest && rule.forced_state == FocusState::Distracted {
            format!("Rest break — '{}' counted as neutral", rule.pattern)
        } else {
            format!("Matched pinned {} rule: '{}'", rule.match_type, rule.pattern)
        };
        return ClassificationResult {
            state: effective_state,
            category: cat,
            category_label: if pomodoro_is_rest && rule.forced_state == FocusState::Distracted {
                "Rest Break".into()
            } else {
                cat.display_name().into()
            },
            confidence: 100,
            study_score: if impact > 0.0 { 5.0 } else { 0.0 },
            distract_score: if impact < 0.0 { 5.0 } else { 0.0 },
            summary,
            signals: vec![EvidenceSignal {
                source: if pomodoro_is_rest && rule.forced_state == FocusState::Distracted {
                    "pomodoro".into()
                } else {
                    "rule".into()
                },
                label: if pomodoro_is_rest && rule.forced_state == FocusState::Distracted {
                    "Pomodoro rest break — distractions count as neutral".into()
                } else {
                    format!("Pinned {} '{}'", rule.match_type, rule.pattern)
                },
                impact,
            }],
            ocr_preview: ocr.preview.clone(),
            ocr_word_count: ocr.word_count,
            ocr_ms: ocr.ocr_ms,
            visual: visual.clone(),
            reused_cache: ocr.reused_cache,
        };
    }

    // 4. Multi-channel weighted evidence scoring
    let mut study_score: f32 = 0.0;
    let mut distract_score: f32 = 0.0;
    let mut signals: Vec<EvidenceSignal> = Vec::with_capacity(14);

    let mut topic_coding: f32 = 0.0;
    let mut topic_math: f32 = 0.0;
    let mut topic_eng_cad: f32 = 0.0;
    let mut topic_notes: f32 = 0.0;
    let mut topic_lectures: f32 = 0.0;
    let mut topic_comm: f32 = 0.0;
    let mut topic_media: f32 = 0.0;
    let mut topic_social_game: f32 = 0.0;

    let mut is_system_shell = false;
    let mut is_cad_or_engineering_app = false;
    let mut is_known_game = false;

    // --- Channel A0: Universal Game Library Path & Game Engine/Title Detector ---
    if let Some(lib_label) = detect_game_install_path(&path_exe_l) {
        is_known_game = true;
        distract_score += 5.5;
        topic_social_game += 6.0;
        signals.push(EvidenceSignal {
            source: "app".into(),
            label: lib_label,
            impact: -5.5,
        });
    } else if let Some(game_label) = detect_game_title_or_process(&proc_l, &title_l) {
        is_known_game = true;
        distract_score += 5.0;
        topic_social_game += 5.5;
        signals.push(EvidenceSignal {
            source: "app".into(),
            label: game_label,
            impact: -5.0,
        });
    }

    // --- Channel A: Process / Application Prior ---
    if !is_known_game {
        if let Some((impact, cat, label)) = score_process(&proc_l, &title_l) {
            if impact > 0.0 {
                study_score += impact;
            } else if impact < 0.0 {
                distract_score += -impact;
            }
            match cat {
                TopicCategory::Coding => topic_coding += impact.abs() + 1.0,
                TopicCategory::MathPhysics => topic_math += impact.abs() + 1.0,
                TopicCategory::EngineeringCad => {
                    topic_eng_cad += impact.abs() + 1.5;
                    is_cad_or_engineering_app = true;
                }
                TopicCategory::NotesReading => topic_notes += impact.abs() + 1.0,
                TopicCategory::LecturesResearch => topic_lectures += impact.abs() + 1.0,
                TopicCategory::Communication => topic_comm += 2.0,
                TopicCategory::MediaVideo => topic_media += impact.abs() + 1.5,
                TopicCategory::SocialGaming => {
                    topic_social_game += impact.abs() + 1.5;
                    is_known_game = true;
                }
                TopicCategory::SystemIdle => is_system_shell = true,
                _ => {}
            }
            signals.push(EvidenceSignal {
                source: "app".into(),
                label,
                impact,
            });
        }
    }

    // --- Channel B: URL Domain & Path Analysis ---
    if !domain_l.is_empty() {
        if let Some((impact, cat, label)) = score_domain_and_path(&domain_l, &path_l, server_port) {
            if impact > 0.0 {
                study_score += impact;
            } else if impact < 0.0 {
                distract_score += -impact;
            }
            match cat {
                TopicCategory::Coding => topic_coding += impact.abs() + 1.2,
                TopicCategory::MathPhysics => topic_math += impact.abs() + 1.2,
                TopicCategory::EngineeringCad => {
                    topic_eng_cad += impact.abs() + 1.2;
                    is_cad_or_engineering_app = true;
                }
                TopicCategory::NotesReading => topic_notes += impact.abs() + 1.2,
                TopicCategory::LecturesResearch => topic_lectures += impact.abs() + 1.2,
                TopicCategory::Communication => topic_comm += 1.5,
                TopicCategory::MediaVideo => topic_media += impact.abs() + 1.2,
                TopicCategory::SocialGaming => topic_social_game += impact.abs() + 1.2,
                _ => {}
            }
            signals.push(EvidenceSignal {
                source: "url".into(),
                label,
                impact,
            });
        }
    }

    // --- Channel C: Title + On-Screen OCR Content Inspection ---
    // Custom user study & distraction keywords
    for kw in &settings.custom_study_keywords {
        let k = kw.trim().to_lowercase();
        if k.len() < 2 {
            continue;
        }
        if contains_whole_phrase(&title_l, &k) || contains_whole_phrase(&ocr_l, &k) {
            study_score += 2.2;
            topic_notes += 1.5;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Custom study keyword: {}", kw.trim()),
                impact: 2.2,
            });
            break;
        }
    }
    for kw in &settings.custom_distract_keywords {
        let k = kw.trim().to_lowercase();
        if k.len() < 2 {
            continue;
        }
        if contains_whole_phrase(&title_l, &k) || contains_whole_phrase(&ocr_l, &k) {
            distract_score += 2.8;
            topic_social_game += 1.8;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Custom distraction keyword: {}", kw.trim()),
                impact: -2.8,
            });
            break;
        }
    }

    // Game HUD / FPS overlay detector on OCR (e.g. "38 FPS", "Orbit Camera", "Gearbox")
    if !is_cad_or_engineering_app && detect_game_hud_ocr(&ocr_l, ocr.word_count) {
        distract_score += 2.8;
        topic_social_game += 3.0;
        signals.push(EvidenceSignal {
            source: "ocr".into(),
            label: "Game HUD / FPS overlay detected".into(),
            impact: -2.8,
        });
    }

    // Only run academic/engineering OCR boosters when NOT already identified as a game
    if !is_known_game {
        // Engineering course code detector (e.g. ECE 310, MATH 241, CS 225, ME 300, PHYS 212)
        if let Some(code) =
            detect_course_code(&window.clean_title).or_else(|| detect_course_code(&ocr.text))
        {
            study_score += 2.4;
            topic_lectures += 1.8;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Course code detected ({})", code),
                impact: 2.4,
            });
        }

        // Math symbols & equation detector
        let (math_sym_score, math_sym_desc) = score_math_symbols(&window.clean_title, &ocr.text);
        if math_sym_score > 0.0 {
            study_score += math_sym_score;
            topic_math += math_sym_score * 1.4;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: math_sym_desc,
                impact: math_sym_score,
            });
        }

        // Code syntax detector (strict — no false hits on "Import bookmarks" or "Select a")
        let (code_syn_score, code_syn_desc) = score_code_syntax(&window.clean_title, &ocr.text);
        if code_syn_score > 0.0 {
            study_score += code_syn_score;
            topic_coding += code_syn_score * 1.4;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: code_syn_desc,
                impact: code_syn_score,
            });
        }

        // Topic keyword banks (whole-word matched!)
        let (m_pts, m_hits) = count_keyword_hits(&title_l, &ocr_l, MATH_PHYSICS_KW, 4.2);
        if m_pts > 0.0 {
            study_score += m_pts;
            topic_math += m_pts * 1.3;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Math/Physics terms: {}", m_hits.join(", ")),
                impact: m_pts,
            });
        }

        let (c_pts, c_hits) = count_keyword_hits(&title_l, &ocr_l, CODING_CS_KW, 4.2);
        if c_pts > 0.0 {
            study_score += c_pts;
            topic_coding += c_pts * 1.3;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Coding/CS terms: {}", c_hits.join(", ")),
                impact: c_pts,
            });
        }

        let (e_pts, e_hits) = count_keyword_hits(&title_l, &ocr_l, ENGINEERING_KW, 4.2);
        if e_pts > 0.0 {
            study_score += e_pts;
            topic_eng_cad += e_pts * 1.35;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Engineering terms: {}", e_hits.join(", ")),
                impact: e_pts,
            });
        }

        let (n_pts, n_hits) = count_keyword_hits(&title_l, &ocr_l, NOTES_ACADEMIC_KW, 3.6);
        if n_pts > 0.0 {
            study_score += n_pts;
            topic_notes += n_pts * 1.1;
            topic_lectures += n_pts * 0.7;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Academic/Notes terms: {}", n_hits.join(", ")),
                impact: n_pts,
            });
        }
    }

    let (d_pts, d_hits) = count_keyword_hits(&title_l, &ocr_l, DISTRACTION_KW, 4.5);
    if d_pts > 0.0 {
        distract_score += d_pts;
        topic_media += d_pts * 0.8;
        topic_social_game += d_pts * 0.9;
        signals.push(EvidenceSignal {
            source: "ocr".into(),
            label: format!("Off-topic/Media cues: {}", d_hits.join(", ")),
            impact: -d_pts,
        });
    }

    // --- Channel D: Fast Visual CV Analysis ---
    // 1. Entertainment video / 3D game visual signature (vivid saturation + active motion + sparse text)
    if visual.high_sat_ratio >= 0.25
        && visual.center_motion >= 0.12
        && ocr.word_count < 35
        && !is_cad_or_engineering_app
    {
        let penalty = if visual.high_sat_ratio >= 0.45 && visual.center_motion >= 0.30 {
            3.2
        } else if visual.high_sat_ratio >= 0.36 {
            2.4
        } else {
            1.6
        };
        distract_score += penalty;
        topic_media += penalty * 0.8;
        topic_social_game += penalty * 0.8;
        signals.push(EvidenceSignal {
            source: "cv".into(),
            label: format!(
                "High-motion vivid media/game ({:.0}% sat, {:.0}% center motion)",
                visual.high_sat_ratio * 100.0,
                visual.center_motion * 100.0
            ),
            impact: -penalty,
        });
    }

    // 2. Clean text/document/IDE layout visual signature (only reinforces existing study evidence)
    if !is_known_game
        && ocr.word_count >= 50
        && visual.bimodal_contrast >= 0.55
        && visual.high_sat_ratio < 0.14
        && study_score >= 1.2
        && distract_score < 1.2
    {
        let boost = 0.65;
        study_score += boost;
        signals.push(EvidenceSignal {
            source: "cv".into(),
            label: format!(
                "Dense structured text/doc layout ({} words, {:.0}% contrast)",
                ocr.word_count,
                visual.bimodal_contrast * 100.0
            ),
            impact: boost,
        });
    }

    // 3. Structured CAD/diagram/schematic visual signature
    if is_cad_or_engineering_app
        && visual.axis_aligned_ratio >= 0.48
        && visual.edge_density >= 0.04
    {
        study_score += 0.8;
        topic_eng_cad += 1.0;
        signals.push(EvidenceSignal {
            source: "cv".into(),
            label: format!(
                "Structured engineering viewport ({:.0}% geometric edges)",
                visual.axis_aligned_ratio * 100.0
            ),
            impact: 0.8,
        });
    }

    // --- Final Decision & Confidence ---
    let net = study_score - distract_score;
    let total_evidence = study_score + distract_score;

    let mut state = if is_system_shell && total_evidence < 1.5 {
        FocusState::Neutral
    } else if net >= 1.4 {
        FocusState::Studying
    } else if net <= -1.2 {
        FocusState::Distracted
    } else if study_score >= 2.4 && study_score > distract_score * 1.25 {
        FocusState::Studying
    } else if distract_score >= 2.0 && distract_score > study_score * 1.15 {
        FocusState::Distracted
    } else {
        FocusState::Neutral
    };

    let mut rest_neutralized = false;
    if pomodoro_is_rest && state == FocusState::Distracted {
        state = FocusState::Neutral;
        rest_neutralized = true;
        signals.insert(
            0,
            EvidenceSignal {
                source: "pomodoro".into(),
                label: "Pomodoro rest break — distractions count as neutral".into(),
                impact: 0.0,
            },
        );
    }

    // Pick best topic category consistent with the state
    let category = match state {
        FocusState::Studying => {
            let candidates = [
                (TopicCategory::Coding, topic_coding),
                (TopicCategory::MathPhysics, topic_math),
                (TopicCategory::EngineeringCad, topic_eng_cad),
                (TopicCategory::NotesReading, topic_notes),
                (TopicCategory::LecturesResearch, topic_lectures),
            ];
            candidates
                .into_iter()
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                .filter(|(_, s)| *s > 0.1)
                .map(|(c, _)| c)
                .unwrap_or(TopicCategory::NotesReading)
        }
        FocusState::Distracted => {
            let candidates = [
                (TopicCategory::SocialGaming, topic_social_game),
                (TopicCategory::MediaVideo, topic_media),
                (TopicCategory::Communication, topic_comm),
            ];
            candidates
                .into_iter()
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                .filter(|(_, s)| *s > 0.1)
                .map(|(c, _)| c)
                .unwrap_or(TopicCategory::SocialGaming)
        }
        FocusState::Neutral => {
            if is_system_shell {
                TopicCategory::SystemIdle
            } else if topic_comm > 1.0 {
                TopicCategory::Communication
            } else {
                TopicCategory::BrowserOther
            }
        }
        FocusState::Idle => TopicCategory::SystemIdle,
    };

    // Calibrated confidence 50..99
    let margin = net.abs();
    let confidence = match state {
        FocusState::Neutral => (58.0 + (20.0 - margin * 10.0).max(0.0)).clamp(50.0, 82.0) as u8,
        _ => (56.0 + margin * 9.5 + (total_evidence * 2.2).min(14.0)).clamp(55.0, 99.0) as u8,
    };

    signals.sort_by(|a, b| {
        b.impact
            .abs()
            .partial_cmp(&a.impact.abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    signals.truncate(6);

    let summary = if rest_neutralized {
        "Rest break — distractions counted as neutral".into()
    } else {
        build_summary(state, category, &signals, window)
    };

    ClassificationResult {
        state,
        category,
        category_label: if rest_neutralized {
            "Rest Break".into()
        } else {
            category.display_name().into()
        },
        confidence,
        study_score: round2(study_score),
        distract_score: round2(distract_score),
        summary,
        signals,
        ocr_preview: ocr.preview.clone(),
        ocr_word_count: ocr.word_count,
        ocr_ms: ocr.ocr_ms,
        visual: visual.clone(),
        reused_cache: ocr.reused_cache,
    }
}

/// Whole-word / whole-phrase boundary check so "beam" never matches "beamng"
/// and "cad" never matches "arcade".
pub fn contains_whole_phrase(haystack: &str, phrase: &str) -> bool {
    if phrase.is_empty() || haystack.len() < phrase.len() {
        return false;
    }
    let h_bytes = haystack.as_bytes();
    let p_len = phrase.len();
    let mut start = 0usize;

    while let Some(rel) = haystack[start..].find(phrase) {
        let idx = start + rel;
        let left_ok = idx == 0 || !h_bytes[idx - 1].is_ascii_alphanumeric();
        let right_idx = idx + p_len;
        let right_ok = right_idx >= h_bytes.len() || !h_bytes[right_idx].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
        // Advance to next valid char boundary if needed
        while start < haystack.len() && !haystack.is_char_boundary(start) {
            start += 1;
        }
        if start >= haystack.len() {
            break;
        }
    }
    false
}

fn detect_game_install_path(path_l: &str) -> Option<String> {
    if path_l.is_empty() {
        return None;
    }
    let game_roots = [
        ("\\steam\\steamapps\\common\\", "Steam game executable"),
        ("\\steamlibrary\\steamapps\\common\\", "Steam library game"),
        ("\\epic games\\", "Epic Games executable"),
        ("\\riot games\\", "Riot Games executable"),
        ("\\xboxgames\\", "Xbox / PC Game Pass game"),
        ("\\gog galaxy\\games\\", "GOG game executable"),
        ("\\ubisoft game launcher\\", "Ubisoft game executable"),
        ("\\ea games\\", "EA game executable"),
        ("\\origin games\\", "Origin game executable"),
        ("\\battle.net\\", "Battle.net game executable"),
    ];
    for (pat, label) in game_roots {
        if path_l.contains(pat) {
            return Some(label.to_string());
        }
    }
    None
}

fn detect_game_title_or_process(proc_l: &str, title_l: &str) -> Option<String> {
    // Known game process substrings
    let game_proc_tokens = [
        "beamng",
        "valorant",
        "leagueclient",
        "league of legends",
        "roblox",
        "minecraft",
        "fortnite",
        "genshin",
        "starrail",
        "eldenring",
        "cyberpunk",
        "overwatch",
        "rocketleague",
        "helldivers",
        "baldursgate",
        "bg3",
        "forzahorizon",
        "assettocorsa",
        "acs.exe",
        "iracing",
        "eurotrucks",
        "amtrucks",
        "gta5",
        "gtav",
        "r5apex",
        "cs2.exe",
        "dota2.exe",
        "terraria",
        "stardew",
        "factorio",
        "rimworld",
        "hollow_knight",
        "warthunder",
        "worldoftanks",
        "escapefromtarkov",
        "destiny2",
        "marvelrivals",
        "pathofexile",
        "diablo",
        "ksp_x64",
        "cities2",
        "palworld",
        "lethal company",
        "among us",
        "osu!.exe",
        "win64-shipping.exe",
    ];
    for tok in game_proc_tokens {
        if proc_l.contains(tok) {
            return Some(format!("PC game detected ({})", proc_l));
        }
    }

    // Window titles with game graphics API tags (e.g. "BeamNG.drive - 0.41 - RELEASE - Vulkan")
    if !matches!(
        proc_l,
        "blender.exe" | "unity.exe" | "unrealeditor.exe" | "godot.exe" | "code.exe" | "chrome.exe" | "firefox.exe" | "msedge.exe"
    ) {
        if title_l.contains("- vulkan")
            || title_l.contains("- directx")
            || title_l.contains("- dx11")
            || title_l.contains("- dx12")
            || title_l.contains("(dx11)")
            || title_l.contains("(dx12)")
            || title_l.contains("(vulkan)")
        {
            return Some(format!("3D game viewport ({})", proc_l));
        }
    }

    if title_l.contains("beamng") {
        return Some("BeamNG.drive game".into());
    }

    None
}

fn detect_game_hud_ocr(ocr_l: &str, word_count: u32) -> bool {
    if word_count > 65 || ocr_l.is_empty() {
        return false;
    }
    // Check for FPS counter like "32 fps", "60 fps", "144 fps"
    let has_fps = contains_whole_phrase(ocr_l, "fps")
        && ocr_l.split_whitespace().collect::<Vec<_>>().windows(2).any(|w| {
            w[1].trim_matches(|c: char| !c.is_ascii_alphanumeric()) == "fps"
                && w[0].chars().all(|c| c.is_ascii_digit())
                && !w[0].is_empty()
        });

    let has_driving_or_game_hud = contains_whole_phrase(ocr_l, "orbit camera")
        || contains_whole_phrase(ocr_l, "driver seat")
        || contains_whole_phrase(ocr_l, "gearbox mode")
        || contains_whole_phrase(ocr_l, "respawn")
        || contains_whole_phrase(ocr_l, "press start")
        || contains_whole_phrase(ocr_l, "pause menu")
        || contains_whole_phrase(ocr_l, "matchmaking");

    has_fps || has_driving_or_game_hud
}

fn is_self_dashboard(
    title_l: &str,
    _domain_l: &str,
    url_full: Option<&str>,
    server_port: u16,
) -> bool {
    if title_l.contains("studypulse") {
        return true;
    }
    if let Some(full) = url_full {
        let port_pat1 = format!("127.0.0.1:{}", server_port);
        let port_pat2 = format!("localhost:{}", server_port);
        if full.contains(&port_pat1) || full.contains(&port_pat2) {
            return true;
        }
    }
    false
}

fn match_user_rule<'a>(
    rules: &'a [Rule],
    proc_l: &str,
    domain_l: &str,
    title_l: &str,
    ocr_l: &str,
) -> Option<&'a Rule> {
    // Prefer specific domain overrides over broader app/keyword rules
    for pass in ["domain", "app", "keyword"] {
        for r in rules {
            if r.match_type != pass {
                continue;
            }
            let pat = r.pattern.trim().to_lowercase();
            if pat.is_empty() {
                continue;
            }
            match pass {
                "domain" => {
                    if !domain_l.is_empty()
                        && (domain_l == pat || domain_l.ends_with(&format!(".{}", pat)))
                    {
                        return Some(r);
                    }
                }
                "app" => {
                    if proc_l == pat
                        || proc_l.trim_end_matches(".exe") == pat.trim_end_matches(".exe")
                    {
                        return Some(r);
                    }
                }
                "keyword" => {
                    if contains_whole_phrase(title_l, &pat) || contains_whole_phrase(ocr_l, &pat) {
                        return Some(r);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn score_process(proc_l: &str, title_l: &str) -> Option<(f32, TopicCategory, String)> {
    // Coding & CS IDEs / Terminals
    if matches!(
        proc_l,
        "code.exe"
            | "cursor.exe"
            | "windsurf.exe"
            | "antigravity.exe"
            | "devenv.exe"
            | "clion64.exe"
            | "pycharm64.exe"
            | "idea64.exe"
            | "rider64.exe"
            | "goland64.exe"
            | "webstorm64.exe"
            | "rustrover64.exe"
            | "datagrip64.exe"
            | "studio64.exe"
            | "nvim.exe"
            | "nvim-qt.exe"
            | "vim.exe"
            | "gvim.exe"
            | "sublime_text.exe"
            | "notepad++.exe"
            | "zed.exe"
            | "eclipse.exe"
            | "stm32cubeide.exe"
            | "arduino ide.exe"
            | "wireshark.exe"
            | "postman.exe"
            | "insomnia.exe"
            | "dbeaver.exe"
    ) {
        return Some((
            4.0,
            TopicCategory::Coding,
            format!("Engineering/Code IDE ({})", proc_l),
        ));
    }

    if matches!(
        proc_l,
        "windowsterminal.exe"
            | "wt.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "cmd.exe"
            | "alacritty.exe"
            | "wezterm-gui.exe"
            | "mintty.exe"
            | "ubuntu.exe"
            | "wsl.exe"
    ) {
        return Some((
            3.2,
            TopicCategory::Coding,
            format!("Terminal / CLI ({})", proc_l),
        ));
    }

    // Engineering, CAD, EDA, Math, Simulation
    if matches!(
        proc_l,
        "matlab.exe"
            | "sldworks.exe"
            | "solidworks.exe"
            | "fusion360.exe"
            | "acad.exe"
            | "inventor.exe"
            | "freecad.exe"
            | "kicad.exe"
            | "pcbnew.exe"
            | "eeschema.exe"
            | "ltspice.exe"
            | "x2.exe"
            | "quartus.exe"
            | "vivado.exe"
            | "workbench.exe"
            | "ansys.exe"
            | "comsol.exe"
            | "labview.exe"
            | "multisim.exe"
            | "blender.exe"
            | "onshape.exe"
            | "prusa-slicer.exe"
            | "bambu-studio.exe"
            | "cura.exe"
    ) {
        return Some((
            4.4,
            TopicCategory::EngineeringCad,
            format!("Engineering / CAD tool ({})", proc_l),
        ));
    }

    if matches!(
        proc_l,
        "mathematica.exe"
            | "wolframnb.exe"
            | "maple.exe"
            | "rstudio.exe"
            | "octave-gui.exe"
            | "calculatorapp.exe"
            | "calc.exe"
    ) {
        return Some((
            3.8,
            TopicCategory::MathPhysics,
            format!("Math/Computing tool ({})", proc_l),
        ));
    }

    // Notes, PDFs, LaTeX, Coursework docs
    if matches!(
        proc_l,
        "obsidian.exe"
            | "notion.exe"
            | "onenote.exe"
            | "logseq.exe"
            | "anki.exe"
            | "zotero.exe"
            | "texstudio.exe"
            | "texmaker.exe"
            | "lyx.exe"
            | "xournalpp.exe"
            | "typora.exe"
            | "goodnotes.exe"
            | "remnote.exe"
    ) {
        return Some((
            3.8,
            TopicCategory::NotesReading,
            format!("Study / Notes app ({})", proc_l),
        ));
    }

    if matches!(
        proc_l,
        "sumatrapdf.exe"
            | "acrobat.exe"
            | "acrord32.exe"
            | "foxitpdfreader.exe"
            | "okular.exe"
            | "calibre.exe"
            | "winword.exe"
            | "excel.exe"
            | "powerpnt.exe"
    ) {
        return Some((
            2.4,
            TopicCategory::NotesReading,
            format!("Document / PDF viewer ({})", proc_l),
        ));
    }

    // AI desktop apps: neutral by default so any user can pin them as Studying or Distraction,
    // otherwise judged by on-screen content!
    if matches!(proc_l, "claude.exe" | "chatgpt.exe") {
        return Some((
            0.3,
            TopicCategory::LecturesResearch,
            format!("AI Assistant ({}) — checking content", proc_l),
        ));
    }

    // Gaming / Entertainment launchers & apps
    if matches!(
        proc_l,
        "steam.exe"
            | "steamwebhelper.exe"
            | "epicgameslauncher.exe"
            | "riotclientservices.exe"
            | "riotclientux.exe"
            | "battle.net.exe"
            | "netflix.exe"
            | "twitch.exe"
            | "xboxapp.exe"
            | "eadesktop.exe"
            | "upc.exe"
            | "goggalaxy.exe"
    ) {
        return Some((
            -4.5,
            TopicCategory::SocialGaming,
            format!("Gaming / Entertainment app ({})", proc_l),
        ));
    }

    if proc_l == "javaw.exe" && title_l.contains("minecraft") {
        return Some((-4.8, TopicCategory::SocialGaming, "Minecraft game window".into()));
    }

    // Communication (ambiguous — can be study group or distraction depending on OCR!)
    if matches!(
        proc_l,
        "discord.exe" | "whatsapp.exe" | "telegram.exe" | "signal.exe"
    ) {
        return Some((
            -2.1,
            TopicCategory::Communication,
            format!("Chat app ({}) — checking content", proc_l),
        ));
    }

    if matches!(proc_l, "slack.exe" | "teams.exe" | "ms-teams.exe" | "zoom.exe") {
        return Some((
            0.4,
            TopicCategory::Communication,
            format!("Collaboration app ({}) — checking content", proc_l),
        ));
    }

    if proc_l == "spotify.exe" {
        return Some((-1.0, TopicCategory::MediaVideo, "Music player focused".into()));
    }

    // System OS shell
    if matches!(
        proc_l,
        "explorer.exe"
            | "searchhost.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "taskmgr.exe"
            | "systemsettings.exe"
            | "lockapp.exe"
            | "snippingtool.exe"
            | "screenclippinghost.exe"
    ) {
        return Some((0.0, TopicCategory::SystemIdle, format!("Windows UI ({})", proc_l)));
    }

    None
}

fn score_domain_and_path(
    domain_l: &str,
    path_l: &str,
    server_port: u16,
) -> Option<(f32, TopicCategory, String)> {
    let matches_dom = |d: &str| domain_l == d || domain_l.ends_with(&format!(".{}", d));

    // Localhost dev server (not our own port)
    if (domain_l == "localhost" || domain_l == "127.0.0.1")
        && !path_l.contains(&server_port.to_string())
    {
        return Some((2.6, TopicCategory::Coding, "Local development server".into()));
    }

    // Coding & CS domains
    for d in [
        "github.com",
        "gitlab.com",
        "bitbucket.org",
        "stackoverflow.com",
        "leetcode.com",
        "neetcode.io",
        "hackerrank.com",
        "codeforces.com",
        "docs.rs",
        "crates.io",
        "rust-lang.org",
        "docs.python.org",
        "pypi.org",
        "cppreference.com",
        "developer.mozilla.org",
        "learn.microsoft.com",
        "colab.research.google.com",
        "kaggle.com",
        "huggingface.co",
        "pytorch.org",
        "numpy.org",
        "scipy.org",
        "w3schools.com",
        "geeksforgeeks.org",
        "codepen.io",
        "replit.com",
        "godbolt.org",
    ] {
        if matches_dom(d) {
            return Some((
                3.8,
                TopicCategory::Coding,
                format!("Coding/CS domain ({})", domain_l),
            ));
        }
    }

    // Math & Physics domains
    for d in [
        "wolframalpha.com",
        "desmos.com",
        "symbolab.com",
        "geogebra.org",
        "math.stackexchange.com",
        "physics.stackexchange.com",
        "mathoverflow.net",
        "tutorial.math.lamar.edu",
        "3blue1brown.com",
        "brilliant.org",
        "khanacademy.org",
        "mathworks.com",
        "julialang.org",
    ] {
        if matches_dom(d) {
            return Some((
                4.0,
                TopicCategory::MathPhysics,
                format!("Math/Physics domain ({})", domain_l),
            ));
        }
    }

    // Engineering / Hardware / CAD / Papers
    for d in [
        "ieee.org",
        "ieeexplore.ieee.org",
        "allaboutcircuits.com",
        "electronics.stackexchange.com",
        "engineering.stackexchange.com",
        "digikey.com",
        "mouser.com",
        "ti.com",
        "analog.com",
        "st.com",
        "espressif.com",
        "engineeringtoolbox.com",
        "matweb.com",
        "cad.onshape.com",
        "tinkercad.com",
        "falstad.com",
        "circuitlab.com",
        "easyeda.com",
        "jlcpcb.com",
        "grabcad.com",
        "mcmaster.com",
    ] {
        if matches_dom(d) {
            return Some((
                3.9,
                TopicCategory::EngineeringCad,
                format!("Engineering domain ({})", domain_l),
            ));
        }
    }

    // Courseware, Research, Academic Papers, Notes
    for d in [
        "arxiv.org",
        "scholar.google.com",
        "acm.org",
        "sciencedirect.com",
        "springer.com",
        "nature.com",
        "researchgate.net",
        "overleaf.com",
        "instructure.com",
        "gradescope.com",
        "piazza.com",
        "edstem.org",
        "blackboard.com",
        "brightspace.com",
        "webassign.net",
        "coursera.org",
        "edx.org",
        "ocw.mit.edu",
        "mit.edu",
        "stanford.edu",
        "berkeley.edu",
        "wikipedia.org",
        "notion.so",
        "ankiweb.net",
        "quizlet.com",
        "chegg.com",
        "docs.google.com",
        "sheets.google.com",
        "slides.google.com",
        "drive.google.com",
        "stackexchange.com",
    ] {
        if matches_dom(d) {
            return Some((
                3.4,
                TopicCategory::LecturesResearch,
                format!("Academic/Study domain ({})", domain_l),
            ));
        }
    }

    if domain_l.ends_with(".edu") {
        return Some((
            3.2,
            TopicCategory::LecturesResearch,
            format!("University domain ({})", domain_l),
        ));
    }

    // --- Ambiguous / Content-Judged Domains ---
    if matches_dom("youtube.com") || matches_dom("youtu.be") {
        if path_l.starts_with("/shorts") {
            return Some((-4.5, TopicCategory::MediaVideo, "YouTube Shorts".into()));
        }
        if path_l == "/" || path_l.starts_with("/feed") {
            return Some((-2.4, TopicCategory::MediaVideo, "YouTube Home/Feed".into()));
        }
        return Some((
            -1.1,
            TopicCategory::MediaVideo,
            "YouTube video — checking title & on-screen content".into(),
        ));
    }

    if matches_dom("reddit.com") {
        if let Some(sub) = extract_subreddit(path_l) {
            if STUDY_SUBREDDITS.contains(&sub.as_str()) {
                return Some((
                    2.8,
                    TopicCategory::EngineeringCad,
                    format!("Engineering/Study subreddit (r/{})", sub),
                ));
            }
            if DISTRACT_SUBREDDITS.contains(&sub.as_str()) {
                return Some((
                    -4.2,
                    TopicCategory::SocialGaming,
                    format!("Entertainment subreddit (r/{})", sub),
                ));
            }
            return Some((
                -1.4,
                TopicCategory::SocialGaming,
                format!("Reddit r/{} — checking content", sub),
            ));
        }
        return Some((-2.6, TopicCategory::SocialGaming, "Reddit feed".into()));
    }

    for d in [
        "chatgpt.com",
        "chat.openai.com",
        "claude.ai",
        "gemini.google.com",
        "perplexity.ai",
        "deepseek.com",
        "copilot.microsoft.com",
    ] {
        if matches_dom(d) {
            return Some((
                0.6,
                TopicCategory::LecturesResearch,
                format!("AI Assistant ({}) — checking prompt content", domain_l),
            ));
        }
    }

    // Strong Distraction Domains
    for d in [
        "tiktok.com",
        "instagram.com",
        "twitch.tv",
        "netflix.com",
        "hulu.com",
        "disneyplus.com",
        "max.com",
        "primevideo.com",
        "crunchyroll.com",
        "espn.com",
        "9gag.com",
        "pinterest.com",
        "facebook.com",
        "threads.net",
        "snapchat.com",
        "tumblr.com",
        "buzzfeed.com",
        "ign.com",
        "kotaku.com",
        "steampowered.com",
        "chess.com",
        "lichess.org",
        "tetr.io",
        "amazon.com",
        "ebay.com",
        "walmart.com",
        "target.com",
        "temu.com",
        "shein.com",
        "doordash.com",
        "ubereats.com",
        "discord.com",
        "spotify.com",
    ] {
        if matches_dom(d) {
            return Some((
                -4.6,
                TopicCategory::SocialGaming,
                format!("Off-topic / Entertainment domain ({})", domain_l),
            ));
        }
    }

    if matches_dom("x.com") || matches_dom("twitter.com") {
        return Some((-3.2, TopicCategory::SocialGaming, "X / Twitter feed".into()));
    }

    if matches_dom("mail.google.com")
        || matches_dom("outlook.live.com")
        || matches_dom("outlook.office.com")
    {
        return Some((0.2, TopicCategory::Communication, format!("Email ({})", domain_l)));
    }

    None
}

fn extract_subreddit(path_l: &str) -> Option<String> {
    let idx = path_l.find("/r/")?;
    let rest = &path_l[idx + 3..];
    let sub = rest.split(['/', '?', '#']).next()?;
    if sub.is_empty() {
        None
    } else {
        Some(sub.to_string())
    }
}

fn detect_course_code(text: &str) -> Option<String> {
    let prefixes = [
        "MATH", "PHYS", "CHEM", "CS", "CSE", "ECE", "EE", "ME", "MECH", "CE", "AE", "AERO",
        "BME", "CHE", "MSE", "ENGR", "ENG", "STAT", "EECS", "CEG", "SYDE", "COMP",
    ];
    let tokens: Vec<&str> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();

    for win in tokens.windows(2) {
        let a = win[0];
        let b = win[1];
        // Require uppercase prefix (e.g. ECE 302, MATH 241) to avoid English words like "me 200"
        if a.chars().all(|c| c.is_ascii_uppercase())
            && prefixes.contains(&a)
            && (b.len() == 3 || b.len() == 4)
            && b.chars().take(3).all(|c| c.is_ascii_digit())
        {
            return Some(format!("{} {}", a, b));
        }
    }
    None
}

fn score_math_symbols(title: &str, ocr: &str) -> (f32, String) {
    let math_chars = [
        '∫', '∑', '∂', '∇', '√', '∞', '≈', '≠', '≤', '≥', '±', 'π', 'θ', 'λ', 'μ', 'σ', 'ω',
        'Ω', 'Δ', 'Φ', 'α', 'β', 'γ', '∈', '∀', '∃',
    ];
    let mut unicode_hits = 0u32;
    for ch in title.chars().chain(ocr.chars()) {
        if math_chars.contains(&ch) {
            unicode_hits += 1;
        }
    }

    let eq_patterns = [
        "dy/dx", "d/dx", "d/dt", "f(x)", "g(x)", "sin(", "cos(", "tan(", "ln(", "log(", "exp(",
        "sqrt(", "lim ", "x^2", "x^3", "e^x",
    ];
    let combined_l = format!("{} {}", title.to_lowercase(), ocr.to_lowercase());
    let mut eq_hits = 0u32;
    for pat in eq_patterns {
        if combined_l.contains(pat) {
            eq_hits += 1;
        }
    }

    let score = ((unicode_hits as f32 * 0.45).min(2.2) + (eq_hits as f32 * 0.6).min(2.2)).min(3.5);
    if score >= 0.85 {
        (
            round2(score),
            format!("Math notation ({} symbols, {} expr patterns)", unicode_hits, eq_hits),
        )
    } else {
        (0.0, String::new())
    }
}

fn score_code_syntax(title: &str, ocr: &str) -> (f32, String) {
    // Only unambiguous programming syntax — never plain English words like "import" or "select"
    let patterns = [
        "pub fn ",
        "fn main",
        "async fn ",
        "struct ",
        "impl ",
        "async def ",
        "#include",
        "std::",
        "nullptr",
        "console.log",
        "println!",
        "printf(",
        "int main(",
        "cargo build",
        "cargo run",
        "cargo test",
        "pytest",
        "npm run",
        "docker compose",
        "endmodule",
        "always @(",
        "traceback (most recent",
        "error[e0",
        "import numpy",
        "import torch",
        "import pandas",
        "import matplotlib",
        "import scipy",
        "use std::",
        "def __init__",
        "#!/usr/bin",
    ];
    let combined_l = format!("{} {}", title.to_lowercase(), ocr.to_lowercase());
    let mut hits = 0u32;
    let mut matched = Vec::new();
    for pat in patterns {
        if combined_l.contains(pat) {
            hits += 1;
            if matched.len() < 4 {
                matched.push(pat.trim());
            }
        }
    }
    if hits >= 2 {
        let score = (hits as f32 * 0.85).min(3.6);
        (round2(score), format!("Code syntax on screen ({})", matched.join(", ")))
    } else if hits == 1 && (combined_l.contains("->") || combined_l.contains("::") || combined_l.contains("!=")) {
        (1.6, format!("Code syntax on screen ({})", matched.join(", ")))
    } else {
        (0.0, String::new())
    }
}

fn count_keyword_hits(
    title_l: &str,
    ocr_l: &str,
    bank: &[&str],
    cap: f32,
) -> (f32, Vec<String>) {
    let mut pts = 0.0f32;
    let mut hits = Vec::new();

    for &kw in bank {
        let in_title = contains_whole_phrase(title_l, kw);
        let in_ocr = !ocr_l.is_empty() && contains_whole_phrase(ocr_l, kw);
        if in_title || in_ocr {
            pts += if in_title { 1.45 } else { 0.85 };
            if hits.len() < 4 {
                hits.push(kw.to_string());
            }
            if pts >= cap {
                pts = cap;
                break;
            }
        }
    }

    (round2(pts), hits)
}

fn build_summary(
    state: FocusState,
    category: TopicCategory,
    signals: &[EvidenceSignal],
    window: &WindowInfo,
) -> String {
    let top_reason = signals
        .first()
        .map(|s| s.label.as_str())
        .unwrap_or("Active window context");
    let source_name = window
        .url_domain
        .as_deref()
        .filter(|d| !d.is_empty())
        .unwrap_or(&window.process_name);
    match state {
        FocusState::Studying => format!(
            "Studying ({}) via {} — {}",
            category.display_name(),
            source_name,
            top_reason
        ),
        FocusState::Distracted => format!(
            "Distracted ({}) via {} — {}",
            category.display_name(),
            source_name,
            top_reason
        ),
        FocusState::Neutral => format!("Neutral ({}) — {}", source_name, top_reason),
        FocusState::Idle => "Away / Idle".into(),
    }
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

const STUDY_SUBREDDITS: &[&str] = &[
    "engineering",
    "engineeringstudents",
    "askengineers",
    "ece",
    "electricalengineering",
    "mechanicalengineering",
    "aerospace",
    "civilengineering",
    "chemicalengineering",
    "embedded",
    "fpga",
    "pcb",
    "electronics",
    "askelectronics",
    "math",
    "learnmath",
    "calculus",
    "physics",
    "askphysics",
    "learnprogramming",
    "programming",
    "rust",
    "cpp",
    "c_programming",
    "python",
    "learnpython",
    "compsci",
    "csmajors",
    "algorithms",
    "machinelearning",
    "matlab",
    "cad",
    "solidworks",
    "homeworkhelp",
    "latex",
    "obsidianmd",
    "anki",
    "controltheory",
    "dsp",
    "robotics",
    "3dprinting",
    "kicad",
];

const DISTRACT_SUBREDDITS: &[&str] = &[
    "memes",
    "dankmemes",
    "funny",
    "gaming",
    "pcgaming",
    "valorant",
    "leagueoflegends",
    "minecraft",
    "beamng",
    "nba",
    "nfl",
    "soccer",
    "movies",
    "television",
    "anime",
    "amitheasshole",
    "aita",
    "tiktokcringe",
    "me_irl",
    "shitposting",
    "popculturechat",
    "celebrity",
    "mildlyinfuriating",
    "askreddit",
    "wallstreetbets",
    "drama",
    "publicfreakout",
    "videos",
];

const MATH_PHYSICS_KW: &[&str] = &[
    "calculus",
    "linear algebra",
    "differential equation",
    "differential equations",
    "laplace transform",
    "laplace",
    "fourier transform",
    "fourier series",
    "eigenvalue",
    "eigenvector",
    "eigenvalues",
    "eigenvectors",
    "determinant",
    "integral",
    "derivative",
    "partial derivative",
    "taylor series",
    "maclaurin",
    "vector space",
    "orthogonal",
    "theorem",
    "lemma",
    "probability distribution",
    "standard deviation",
    "gaussian",
    "bayes theorem",
    "markov chain",
    "stochastic",
    "convex optimization",
    "polynomial",
    "trigonometry",
    "complex numbers",
    "phasor",
    "thermodynamics",
    "entropy",
    "enthalpy",
    "kinematics",
    "angular momentum",
    "electromagnetism",
    "maxwell equations",
    "electric field",
    "magnetic field",
    "quantum mechanics",
    "schrodinger",
    "hamiltonian",
    "lagrangian",
    "3blue1brown",
    "gilbert strang",
    "professor leonard",
];

const CODING_CS_KW: &[&str] = &[
    "algorithm",
    "algorithms",
    "data structure",
    "data structures",
    "binary tree",
    "linked list",
    "hash map",
    "dynamic programming",
    "recursion",
    "time complexity",
    "compiler",
    "operating system",
    "mutex",
    "semaphore",
    "deadlock",
    "concurrency",
    "tcp/ip",
    "rest api",
    "postgresql",
    "sqlite",
    "kubernetes",
    "verilog",
    "vhdl",
    "systemverilog",
    "pull request",
    "stack trace",
    "unit test",
    "neural network",
    "gradient descent",
    "backpropagation",
    "pytorch",
    "numpy",
    "cmake",
    "makefile",
    "typescript",
    "javascript",
    "python",
    "c++",
    "rust lang",
    "cargo",
];

const ENGINEERING_KW: &[&str] = &[
    "circuit analysis",
    "resistor",
    "capacitor",
    "inductor",
    "impedance",
    "reactance",
    "kirchhoff",
    "thevenin",
    "norton equivalent",
    "op-amp",
    "op amp",
    "mosfet",
    "mosfets",
    "cmos",
    "nmos",
    "pmos",
    "field-effect",
    "transconductance",
    "common-gate",
    "common-source",
    "common-emitter",
    "common-drain",
    "source follower",
    "body effect",
    "current mirror",
    "dependent source",
    "dependent sources",
    "voltage gain",
    "t-model",
    "small-signal",
    "small signal",
    "ac ground",
    "ac circuit",
    "short circuit",
    "open circuit",
    "kvl",
    "kcl",
    "rin",
    "rout",
    "vdd",
    "vss",
    "transistor",
    "transistors",
    "bjt",
    "diode",
    "rectifier",
    "oscilloscope",
    "bode plot",
    "nyquist",
    "transfer function",
    "control system",
    "pid controller",
    "state space",
    "feedback loop",
    "signal processing",
    "low-pass filter",
    "bandpass filter",
    "sampling rate",
    "microcontroller",
    "stm32",
    "esp32",
    "arduino",
    "fpga",
    "pcb layout",
    "schematic",
    "datasheet",
    "pinout",
    "shear stress",
    "stress-strain",
    "young's modulus",
    "bending moment",
    "beam bending",
    "cantilever beam",
    "truss analysis",
    "finite element",
    "fluid mechanics",
    "reynolds number",
    "bernoulli",
    "navier-stokes",
    "heat transfer",
    "solidworks",
    "autocad",
    "fusion 360",
    "matlab",
    "simulink",
    "ltspice",
    "kicad",
];

const NOTES_ACADEMIC_KW: &[&str] = &[
    "lecture",
    "slides",
    "syllabus",
    "homework",
    "assignment",
    "problem set",
    "pset",
    "lab report",
    "midterm",
    "final exam",
    "practice exam",
    "study guide",
    "formula sheet",
    "cheat sheet",
    "textbook",
    "worked example",
    "bibliography",
    "arxiv",
    "ieee",
    "flashcard",
    "obsidian",
    "latex",
    "overleaf",
    "mit ocw",
    "gradescope",
    "professor",
    "rubric",
];

const DISTRACTION_KW: &[&str] = &[
    "youtube shorts",
    "#shorts",
    "tiktok",
    "reels",
    "instagram",
    "gameplay",
    "playthrough",
    "game walkthrough",
    "speedrun",
    "matchmaking",
    "leaderboard",
    "battle pass",
    "valorant",
    "league of legends",
    "minecraft",
    "fortnite",
    "elden ring",
    "beamng",
    "unboxing",
    "tier list",
    "reacts to",
    "prank",
    "celebrity",
    "memes",
    "funny moments",
    "try not to laugh",
    "vlog",
    "official trailer",
    "music video",
    "live stream",
    "subathon",
    "twitch chat",
    "add to cart",
    "buy now",
    "checkout",
    "esports",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_win(proc: &str, title: &str, domain: Option<&str>, path: Option<&str>) -> WindowInfo {
        WindowInfo {
            process_name: proc.into(),
            window_title: title.into(),
            clean_title: title.into(),
            is_browser: domain.is_some(),
            url_domain: domain.map(Into::into),
            url_path: path.map(Into::into),
            url_full: domain.map(|d| format!("https://{}{}", d, path.unwrap_or("/"))),
            ..Default::default()
        }
    }

    #[test]
    fn beamng_is_never_studying() {
        let mut win = mk_win(
            "BeamNG.drive.x64.exe",
            "BeamNG.drive - 0.41.0.0.332972 - RELEASE - Vulkan",
            None,
            None,
        );
        win.process_path = r"C:\Program Files (x86)\Steam\steamapps\common\BeamNG.drive\Bin64\BeamNG.drive.x64.exe".into();
        let ocr = OcrAnalysis {
            text: "38 FPS Please make a U-turn when possible Orbit Camera".into(),
            word_count: 10,
            ..Default::default()
        };
        let visual = VisualMetrics {
            high_sat_ratio: 0.84,
            center_motion: 0.88,
            ..Default::default()
        };
        let res = classify_activity(&win, &ocr, &visual, &[], &AppSettings::default(), 18420, false);
        assert_eq!(res.state, FocusState::Distracted);
        assert_eq!(res.category, TopicCategory::SocialGaming);

        // During a Pomodoro rest break, distractions must count as Neutral!
        let rest_res = classify_activity(&win, &ocr, &visual, &[], &AppSettings::default(), 18420, true);
        assert_eq!(rest_res.state, FocusState::Neutral);
        assert_eq!(rest_res.category_label, "Rest Break");
    }

    #[test]
    fn firefox_instagram_is_distracted_not_studying() {
        let win = mk_win("firefox.exe", "(3) Instagram", Some("instagram.com"), None);
        let ocr = OcrAnalysis {
            text: "Following For you likes comments reels".into(),
            word_count: 15,
            ..Default::default()
        };
        let res = classify_activity(&win, &ocr, &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_eq!(res.state, FocusState::Distracted);
    }

    #[test]
    fn firefox_bookmarks_import_is_not_coding() {
        let win = mk_win("firefox.exe", "Mozilla Firefox", None, None);
        let ocr = OcrAnalysis {
            text: "Import bookmarks... Select a tab Search with Google".into(),
            word_count: 8,
            ..Default::default()
        };
        let res = classify_activity(&win, &ocr, &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_ne!(res.state, FocusState::Studying);
    }

    #[test]
    fn youtube_lecture_with_math_is_studying() {
        let win = mk_win(
            "chrome.exe",
            "3Blue1Brown - Eigenvectors and eigenvalues | Essence of linear algebra",
            Some("youtube.com"),
            Some("/watch?v=PFDu9oVAE-g"),
        );
        let ocr = OcrAnalysis {
            text: "Av = λv determinant linear transformation theorem".into(),
            word_count: 42,
            ..Default::default()
        };
        let res = classify_activity(&win, &ocr, &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_eq!(res.state, FocusState::Studying);
        assert_eq!(res.category, TopicCategory::MathPhysics);
    }

    #[test]
    fn youtube_shorts_is_distracted() {
        let win = mk_win(
            "chrome.exe",
            "Crazy Minecraft Prank #shorts",
            Some("youtube.com"),
            Some("/shorts/abc123"),
        );
        let res = classify_activity(&win, &OcrAnalysis::default(), &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_eq!(res.state, FocusState::Distracted);
    }

    #[test]
    fn reddit_engineering_vs_memes() {
        let eng = mk_win(
            "msedge.exe",
            "Help with op-amp Bode plot phase margin",
            Some("reddit.com"),
            Some("/r/ECE/comments/xyz/bode_plot"),
        );
        let res_eng = classify_activity(&eng, &OcrAnalysis::default(), &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_eq!(res_eng.state, FocusState::Studying);

        let memes = mk_win(
            "msedge.exe",
            "Funny dog meme",
            Some("reddit.com"),
            Some("/r/memes/comments/123/dog"),
        );
        let res_memes = classify_activity(&memes, &OcrAnalysis::default(), &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_eq!(res_memes.state, FocusState::Distracted);
    }

    #[test]
    fn chatgpt_coding_ocr_is_studying() {
        let win = mk_win("chrome.exe", "ChatGPT", Some("chatgpt.com"), Some("/c/123"));
        let ocr = OcrAnalysis {
            text: "pub fn solve_ode(dt: f64) -> Vec<f64> { // Runge-Kutta differential equation }".into(),
            word_count: 55,
            ..Default::default()
        };
        let res = classify_activity(&win, &ocr, &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_eq!(res.state, FocusState::Studying);
    }

    #[test]
    fn claude_ece_walkthrough_with_shorts_is_studying() {
        let win = mk_win(
            "firefox.exe",
            "Slides 66–70 walkthrough - Claude",
            Some("claude.ai"),
            Some("/chat/4fd50d63"),
        );
        let ocr = OcrAnalysis {
            text: "Slides 66-70 walkthrough Result Approximation Av Rin Rout V_BIAS shorts to AC ground. Write every KCL as all currents leaving = 0. Next is C-20, the CMOS source follower (common-drain). body effect current mirror".into(),
            word_count: 35,
            ..Default::default()
        };
        let res = classify_activity(&win, &ocr, &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_eq!(res.state, FocusState::Studying);
        assert_eq!(res.category, TopicCategory::EngineeringCad);
    }

    #[test]
    fn split_screen_combination_rules() {
        // User marks Claude Desktop as distracted, leaves Claude Web / PDF as studying/neutral
        let user_rules = vec![Rule {
            id: 1,
            match_type: "app".into(),
            pattern: "claude.exe".into(),
            forced_state: FocusState::Distracted,
            forced_category: None,
        }];

        let claude_desk = WindowInfo {
            hwnd: 101,
            process_name: "claude.exe".into(),
            clean_title: "Claude".into(),
            ..Default::default()
        };
        let study_pdf = WindowInfo {
            hwnd: 102,
            process_name: "firefox.exe".into(),
            clean_title: "ECE 302 Notes - MOSFETs".into(),
            is_browser: true,
            ..Default::default()
        };
        let neutral_app = WindowInfo {
            hwnd: 103,
            process_name: "notepad.exe".into(),
            clean_title: "Scratchpad".into(),
            ..Default::default()
        };
        let ece_ocr = OcrAnalysis {
            text: "Problem C-19 CMOS common-gate MOSFET KCL".into(),
            word_count: 30,
            ..Default::default()
        };

        // 1. distracted + studying = distracted (even when focused on the study PDF!)
        let (win1, res1) = classify_screen(
            &study_pdf,
            &[study_pdf.clone(), claude_desk.clone()],
            &ece_ocr,
            &VisualMetrics::default(),
            &user_rules,
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res1.state, FocusState::Distracted);
        assert_eq!(win1.process_name, "claude.exe");

        // 2. distracted + neutral = distracted
        let (_, res2) = classify_screen(
            &neutral_app,
            &[neutral_app.clone(), claude_desk.clone()],
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &user_rules,
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res2.state, FocusState::Distracted);

        // 3. studying + neutral = studying (even when focused on the neutral window!)
        let (_, res3) = classify_screen(
            &neutral_app,
            &[neutral_app.clone(), study_pdf.clone()],
            &ece_ocr,
            &VisualMetrics::default(),
            &user_rules,
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res3.state, FocusState::Studying);

        // 4. distracted + studying during Pomodoro Rest Break = Neutral!
        let (_, res4) = classify_screen(
            &study_pdf,
            &[study_pdf.clone(), claude_desk.clone()],
            &ece_ocr,
            &VisualMetrics::default(),
            &user_rules,
            &AppSettings::default(),
            18420,
            true,
        );
        assert_eq!(res4.state, FocusState::Neutral);
    }

    #[test]
    fn self_dashboard_is_neutral_tracker_ui() {
        let win = mk_win("chrome.exe", "🟢 1:12 · StudyPulse", Some("127.0.0.1"), Some("/"));
        let res = classify_activity(&win, &OcrAnalysis::default(), &VisualMetrics::default(), &[], &AppSettings::default(), 18420, false);
        assert_eq!(res.state, FocusState::Neutral);
        assert_eq!(res.category, TopicCategory::TrackerUi);
    }
}
