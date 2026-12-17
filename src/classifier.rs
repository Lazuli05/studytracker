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
/// Returns the deciding window alongside the combined `ClassificationResult`.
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
    //      leaking study text onto a distracting window)
    //    - Also evaluate full-screen OCR + CV content for non-distracting windows
    let empty_ocr = OcrAnalysis::default();
    let empty_vis = VisualMetrics::default();

    let mut best_distracted: Option<(WindowInfo, ClassificationResult)> = None;
    let mut best_studying: Option<(WindowInfo, ClassificationResult)> = None;
    let mut best_neutral: Option<(WindowInfo, ClassificationResult)> = None;

    for w in &non_dashboard {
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

    // 1. Check if user is viewing our own StudyPulse dashboard tab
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

    // 2. AFK check: idle_timeout_secs (default 4 min) with no mouse input = AFK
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

    // 3. User-pinned rules ALWAYS take top priority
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
            format!("Pinned {} rule: '{}'", rule.match_type, rule.pattern)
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

    // 4. General-purpose weighted evidence scoring
    let mut study_score: f32 = 0.0;
    let mut distract_score: f32 = 0.0;
    let mut signals: Vec<EvidenceSignal> = Vec::with_capacity(12);

    let mut topic_tools: f32 = 0.0;
    let mut topic_notes: f32 = 0.0;
    let mut topic_research: f32 = 0.0;
    let mut topic_comm: f32 = 0.0;
    let mut topic_media: f32 = 0.0;
    let mut topic_social_game: f32 = 0.0;

    let mut is_system_shell = false;
    let mut is_known_game = false;

    // --- Channel A0: Universal Game Library Path & Game Title Detector ---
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

    // --- Channel A: Sensible Default App Priors ---
    if !is_known_game {
        if let Some((impact, cat, label)) = score_process(&proc_l, &title_l) {
            if impact > 0.0 {
                study_score += impact;
            } else if impact < 0.0 {
                distract_score += -impact;
            }
            match cat {
                TopicCategory::StudyTools => topic_tools += impact.abs() + 1.0,
                TopicCategory::NotesReading => topic_notes += impact.abs() + 1.0,
                TopicCategory::LecturesResearch => topic_research += impact.abs() + 1.0,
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

    // --- Channel B: Sensible Default Domain Priors ---
    if !domain_l.is_empty() {
        if let Some((impact, cat, label)) = score_domain_and_path(&domain_l, &path_l, server_port) {
            if impact > 0.0 {
                study_score += impact;
            } else if impact < 0.0 {
                distract_score += -impact;
            }
            match cat {
                TopicCategory::StudyTools => topic_tools += impact.abs() + 1.2,
                TopicCategory::NotesReading => topic_notes += impact.abs() + 1.2,
                TopicCategory::LecturesResearch => topic_research += impact.abs() + 1.2,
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
    // User's own study & distraction keywords
    for kw in &settings.custom_study_keywords {
        let k = kw.trim().to_lowercase();
        if k.len() < 2 {
            continue;
        }
        if contains_whole_phrase(&title_l, &k) || contains_whole_phrase(&ocr_l, &k) {
            study_score += 2.4;
            topic_notes += 1.6;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Your study topic: {}", kw.trim()),
                impact: 2.4,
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
                label: format!("Your distraction keyword: {}", kw.trim()),
                impact: -2.8,
            });
            break;
        }
    }

    // Game HUD / FPS overlay detector on OCR
    if detect_game_hud_ocr(&ocr_l, ocr.word_count) {
        distract_score += 2.8;
        topic_social_game += 3.0;
        signals.push(EvidenceSignal {
            source: "ocr".into(),
            label: "Game HUD / FPS overlay detected".into(),
            impact: -2.8,
        });
    }

    // General-purpose study / academic cues (applicable to any subject)
    if !is_known_game {
        let (n_pts, n_hits) = count_keyword_hits(&title_l, &ocr_l, STUDY_GENERAL_KW, 3.8);
        if n_pts > 0.0 {
            study_score += n_pts;
            topic_notes += n_pts * 1.1;
            topic_research += n_pts * 0.8;
            signals.push(EvidenceSignal {
                source: "ocr".into(),
                label: format!("Study & reading cues: {}", n_hits.join(", ")),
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
            label: format!("Distraction cues: {}", d_hits.join(", ")),
            impact: -d_pts,
        });
    }

    // --- Channel D: Fast Visual CV Analysis ---
    // 1. High-motion vivid entertainment video or game signature
    if visual.high_sat_ratio >= 0.25 && visual.center_motion >= 0.12 && ocr.word_count < 35 {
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
                "High-motion vivid media ({:.0}% sat, {:.0}% motion)",
                visual.high_sat_ratio * 100.0,
                visual.center_motion * 100.0
            ),
            impact: -penalty,
        });
    }

    // 2. Clean text/document layout signature (reinforces study evidence)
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
                "Clean reading layout ({} words, {:.0}% contrast)",
                ocr.word_count,
                visual.bimodal_contrast * 100.0
            ),
            impact: boost,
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

    let category = match state {
        FocusState::Studying => {
            let candidates = [
                (TopicCategory::NotesReading, topic_notes),
                (TopicCategory::LecturesResearch, topic_research),
                (TopicCategory::StudyTools, topic_tools),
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

/// Whole-word / whole-phrase boundary check so partial substrings never false-match.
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
        ("\\steam\\steamapps\\common\\", "Steam game"),
        ("\\steamlibrary\\steamapps\\common\\", "Steam library game"),
        ("\\epic games\\", "Epic Games title"),
        ("\\riot games\\", "Riot Games title"),
        ("\\xboxgames\\", "Xbox / Game Pass title"),
        ("\\gog galaxy\\games\\", "GOG game"),
        ("\\ubisoft game launcher\\", "Ubisoft game"),
        ("\\ea games\\", "EA game"),
        ("\\origin games\\", "Origin game"),
        ("\\battle.net\\", "Battle.net game"),
    ];
    for (pat, label) in game_roots {
        if path_l.contains(pat) {
            return Some(label.to_string());
        }
    }
    None
}

fn detect_game_title_or_process(proc_l: &str, title_l: &str) -> Option<String> {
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
        "cities2",
        "palworld",
        "lethal company",
        "among us",
        "osu!.exe",
        "win64-shipping.exe",
    ];
    for tok in game_proc_tokens {
        if proc_l.contains(tok) {
            return Some(format!("Game detected ({})", proc_l));
        }
    }

    if !matches!(
        proc_l,
        "blender.exe"
            | "unity.exe"
            | "unrealeditor.exe"
            | "godot.exe"
            | "code.exe"
            | "chrome.exe"
            | "firefox.exe"
            | "msedge.exe"
    ) {
        if title_l.contains("- vulkan")
            || title_l.contains("- directx")
            || title_l.contains("- dx11")
            || title_l.contains("- dx12")
            || title_l.contains("(dx11)")
            || title_l.contains("(dx12)")
            || title_l.contains("(vulkan)")
        {
            return Some(format!("3D game window ({})", proc_l));
        }
    }

    if title_l.contains("beamng") {
        return Some("Game window".into());
    }

    None
}

fn detect_game_hud_ocr(ocr_l: &str, word_count: u32) -> bool {
    if word_count > 65 || ocr_l.is_empty() {
        return false;
    }
    let has_fps = contains_whole_phrase(ocr_l, "fps")
        && ocr_l.split_whitespace().collect::<Vec<_>>().windows(2).any(|w| {
            w[1].trim_matches(|c: char| !c.is_ascii_alphanumeric()) == "fps"
                && w[0].chars().all(|c| c.is_ascii_digit())
                && !w[0].is_empty()
        });

    let has_game_hud = contains_whole_phrase(ocr_l, "orbit camera")
        || contains_whole_phrase(ocr_l, "driver seat")
        || contains_whole_phrase(ocr_l, "gearbox mode")
        || contains_whole_phrase(ocr_l, "respawn")
        || contains_whole_phrase(ocr_l, "press start")
        || contains_whole_phrase(ocr_l, "pause menu")
        || contains_whole_phrase(ocr_l, "matchmaking");

    has_fps || has_game_hud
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
    // Notes, Reading, Flashcards, Writing
    if matches!(
        proc_l,
        "obsidian.exe"
            | "notion.exe"
            | "onenote.exe"
            | "logseq.exe"
            | "anki.exe"
            | "zotero.exe"
            | "typora.exe"
            | "goodnotes.exe"
            | "remnote.exe"
            | "xournalpp.exe"
            | "scrivener.exe"
    ) {
        return Some((
            3.8,
            TopicCategory::NotesReading,
            format!("Notes & study app ({})", proc_l),
        ));
    }

    // Documents, Spreadsheets, Presentations, PDFs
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
            | "soffice.bin"
    ) {
        return Some((
            2.6,
            TopicCategory::NotesReading,
            format!("Document / PDF app ({})", proc_l),
        ));
    }

    // Editors, Terminals, & Productivity Tools
    if matches!(
        proc_l,
        "code.exe"
            | "cursor.exe"
            | "windsurf.exe"
            | "devenv.exe"
            | "pycharm64.exe"
            | "idea64.exe"
            | "clion64.exe"
            | "rider64.exe"
            | "webstorm64.exe"
            | "zed.exe"
            | "sublime_text.exe"
            | "notepad++.exe"
            | "nvim.exe"
            | "vim.exe"
            | "rstudio.exe"
            | "texstudio.exe"
            | "texmaker.exe"
            | "figma.exe"
            | "blender.exe"
    ) {
        return Some((
            3.2,
            TopicCategory::StudyTools,
            format!("Work tool ({})", proc_l),
        ));
    }

    // AI desktop apps: neutral by default so you decide if they're Studying or Distraction
    if matches!(proc_l, "claude.exe" | "chatgpt.exe") {
        return Some((
            0.2,
            TopicCategory::LecturesResearch,
            format!("AI app ({}) — mark Studying or Distraction to pin", proc_l),
        ));
    }

    // Gaming / Entertainment launchers & apps (Distraction by default)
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
        return Some((-4.8, TopicCategory::SocialGaming, "Game window".into()));
    }

    // Chat apps (distraction by default unless pinned)
    if matches!(
        proc_l,
        "discord.exe" | "whatsapp.exe" | "telegram.exe" | "signal.exe"
    ) {
        return Some((
            -2.1,
            TopicCategory::Communication,
            format!("Chat app ({})", proc_l),
        ));
    }

    if matches!(proc_l, "slack.exe" | "teams.exe" | "ms-teams.exe" | "zoom.exe") {
        return Some((
            0.3,
            TopicCategory::Communication,
            format!("Collaboration app ({})", proc_l),
        ));
    }

    if proc_l == "spotify.exe" {
        return Some((-1.0, TopicCategory::MediaVideo, "Music app focused".into()));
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

    if (domain_l == "localhost" || domain_l == "127.0.0.1")
        && !path_l.contains(&server_port.to_string())
    {
        return Some((2.2, TopicCategory::StudyTools, "Local workspace".into()));
    }

    // Universal Learning, Docs, Coursework, & Research Domains
    for d in [
        "scholar.google.com",
        "wikipedia.org",
        "arxiv.org",
        "pubmed.ncbi.nlm.nih.gov",
        "jstor.org",
        "sciencedirect.com",
        "springer.com",
        "nature.com",
        "researchgate.net",
        "khanacademy.org",
        "coursera.org",
        "edx.org",
        "brilliant.org",
        "duolingo.com",
        "quizlet.com",
        "ankiweb.net",
        "notion.so",
        "overleaf.com",
        "instructure.com",
        "gradescope.com",
        "piazza.com",
        "edstem.org",
        "blackboard.com",
        "brightspace.com",
        "webassign.net",
        "docs.google.com",
        "sheets.google.com",
        "slides.google.com",
        "drive.google.com",
        "wolframalpha.com",
        "desmos.com",
        "github.com",
        "stackoverflow.com",
        "stackexchange.com",
        "developer.mozilla.org",
    ] {
        if matches_dom(d) {
            return Some((
                3.4,
                TopicCategory::LecturesResearch,
                format!("Study & reference site ({})", domain_l),
            ));
        }
    }

    if domain_l.ends_with(".edu") {
        return Some((
            3.2,
            TopicCategory::LecturesResearch,
            format!("School / University site ({})", domain_l),
        ));
    }

    // YouTube: Shorts & Home feed are distractions by default; watch pages judged by title/OCR or user pin
    if matches_dom("youtube.com") || matches_dom("youtu.be") {
        if path_l.starts_with("/shorts") {
            return Some((-4.6, TopicCategory::MediaVideo, "YouTube Shorts".into()));
        }
        if path_l == "/" || path_l.starts_with("/feed") {
            return Some((-2.6, TopicCategory::MediaVideo, "YouTube Home / Feed".into()));
        }
        return Some((
            -1.2,
            TopicCategory::MediaVideo,
            "YouTube video — checking title & on-screen content".into(),
        ));
    }

    // AI web apps: neutral prior — judged by on-screen content or your own pin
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
                0.4,
                TopicCategory::LecturesResearch,
                format!("AI Assistant ({}) — checking content", domain_l),
            ));
        }
    }

    // Sensible Default Distractions (Social, Short-Form Feeds, Reddit, Streaming, Gaming, Shopping)
    for d in [
        "instagram.com",
        "reddit.com",
        "old.reddit.com",
        "tiktok.com",
        "x.com",
        "twitter.com",
        "facebook.com",
        "threads.net",
        "snapchat.com",
        "pinterest.com",
        "tumblr.com",
        "9gag.com",
        "buzzfeed.com",
        "twitch.tv",
        "netflix.com",
        "hulu.com",
        "disneyplus.com",
        "max.com",
        "primevideo.com",
        "crunchyroll.com",
        "espn.com",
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
                format!("Default distraction site ({})", domain_l),
            ));
        }
    }

    if matches_dom("mail.google.com")
        || matches_dom("outlook.live.com")
        || matches_dom("outlook.office.com")
    {
        return Some((0.1, TopicCategory::Communication, format!("Email ({})", domain_l)));
    }

    None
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
        FocusState::Idle => "AFK / Away".into(),
    }
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

const STUDY_GENERAL_KW: &[&str] = &[
    "lecture",
    "slides",
    "syllabus",
    "homework",
    "assignment",
    "essay",
    "thesis",
    "chapter",
    "textbook",
    "midterm",
    "final exam",
    "practice exam",
    "study guide",
    "flashcard",
    "flashcards",
    "bibliography",
    "abstract",
    "citations",
    "workbook",
    "problem set",
    "worksheet",
    "research paper",
    "literature review",
    "reading notes",
    "summary",
    "glossary",
    "rubric",
    "quiz",
    "tutorial",
    "coursework",
    "definition",
    "outline",
    "annotated",
];

const DISTRACTION_KW: &[&str] = &[
    "instagram",
    "reddit",
    "tiktok",
    "reels",
    "youtube shorts",
    "#shorts",
    "twitch",
    "netflix",
    "gameplay",
    "playthrough",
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
    fn games_are_distracted_by_default() {
        let mut win = mk_win(
            "BeamNG.drive.x64.exe",
            "BeamNG.drive - 0.41 - RELEASE - Vulkan",
            None,
            None,
        );
        win.process_path = "C:\\Program Files (x86)\\Steam\\steamapps\\common\\BeamNG.drive\\Bin64\\BeamNG.drive.x64.exe".into();
        let res = classify_activity(
            &win,
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res.state, FocusState::Distracted);
        assert_eq!(res.category, TopicCategory::SocialGaming);
    }

    #[test]
    fn instagram_and_reddit_are_distractions_by_default() {
        let ig = mk_win("firefox.exe", "Instagram", Some("instagram.com"), Some("/"));
        let res_ig = classify_activity(
            &ig,
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res_ig.state, FocusState::Distracted);

        let rd = mk_win("firefox.exe", "Reddit", Some("reddit.com"), Some("/r/all"));
        let res_rd = classify_activity(
            &rd,
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res_rd.state, FocusState::Distracted);
    }

    #[test]
    fn user_rule_overrides_default_distraction() {
        let rd = mk_win("firefox.exe", "Reddit", Some("reddit.com"), Some("/r/languagelearning"));
        let rules = vec![Rule {
            id: 1,
            match_type: "domain".into(),
            pattern: "reddit.com".into(),
            forced_state: FocusState::Studying,
            forced_category: None,
        }];
        let res = classify_activity(
            &rd,
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &rules,
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res.state, FocusState::Studying);
    }

    #[test]
    fn youtube_shorts_is_distracted() {
        let win = mk_win(
            "firefox.exe",
            "Funny dog clip #shorts",
            Some("youtube.com"),
            Some("/shorts/abc123"),
        );
        let res = classify_activity(
            &win,
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res.state, FocusState::Distracted);
    }

    #[test]
    fn general_study_reading_is_studying() {
        let win = mk_win("firefox.exe", "Chapter 5 Lecture Notes & Study Guide", Some("docs.google.com"), Some("/document/d/123"));
        let res = classify_activity(
            &win,
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res.state, FocusState::Studying);
    }

    #[test]
    fn split_screen_combination_rules() {
        let settings = AppSettings::default();
        let study_win = WindowInfo {
            hwnd: 1,
            process_name: "obsidian.exe".into(),
            clean_title: "History Essay Outline".into(),
            ..Default::default()
        };
        let dist_win = WindowInfo {
            hwnd: 2,
            process_name: "firefox.exe".into(),
            clean_title: "Instagram Reels".into(),
            is_browser: true,
            url_domain: Some("instagram.com".into()),
            url_path: Some("/reels/".into()),
            ..Default::default()
        };
        let neutral_win = WindowInfo {
            hwnd: 3,
            process_name: "explorer.exe".into(),
            clean_title: "Downloads".into(),
            ..Default::default()
        };

        // distracted + studying = distracted
        let (_, r1) = classify_screen(
            &study_win,
            &[study_win.clone(), dist_win.clone()],
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &settings,
            18420,
            false,
        );
        assert_eq!(r1.state, FocusState::Distracted);

        // distracted + neutral = distracted
        let (_, r2) = classify_screen(
            &neutral_win,
            &[neutral_win.clone(), dist_win.clone()],
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &settings,
            18420,
            false,
        );
        assert_eq!(r2.state, FocusState::Distracted);

        // studying + neutral = studying
        let (_, r3) = classify_screen(
            &neutral_win,
            &[neutral_win.clone(), study_win.clone()],
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &settings,
            18420,
            false,
        );
        assert_eq!(r3.state, FocusState::Studying);

        // distracted during pomodoro break = neutral
        let (_, r4) = classify_screen(
            &dist_win,
            &[dist_win.clone()],
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &settings,
            18420,
            true,
        );
        assert_eq!(r4.state, FocusState::Neutral);
    }

    #[test]
    fn self_dashboard_is_neutral_tracker_ui() {
        let win = mk_win("firefox.exe", "StudyPulse", Some("127.0.0.1"), Some("/"));
        let res = classify_activity(
            &win,
            &OcrAnalysis::default(),
            &VisualMetrics::default(),
            &[],
            &AppSettings::default(),
            18420,
            false,
        );
        assert_eq!(res.state, FocusState::Neutral);
        assert_eq!(res.category, TopicCategory::TrackerUi);
    }
}
