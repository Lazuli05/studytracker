use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use tokio::sync::broadcast;

use crate::classifier::classify_screen;
use crate::models::{
    AppSettings, ClassificationResult, FocusState, LiveSnapshot, OcrAnalysis, PomodoroActionRequest,
    PomodoroPhase, PomodoroSnapshot, ProcessStats, Rule, TopicCategory, VisualMetrics, WindowInfo,
};
use crate::ocr_cv::{analyze_visual_features, compute_thumbnail_deltas, WindowsOcr};
use crate::storage::{compute_focus_score, Storage};
use crate::win_inspect::{
    capture_fullscreen_bgra, encode_preview_bmp, ResourceMonitor, WindowsInspector, THUMB_LEN,
};

pub struct PomodoroEngine {
    phase: PomodoroPhase,
    running: bool,
    focus_mins: u32,
    rest_mins: u32,
    remaining_secs: u64,
    total_phase_secs: u64,
    target_end: Option<Instant>,
    completed_sessions: u32,
    goal_text: String,
    phase_ended_seq: u64,
}

impl Default for PomodoroEngine {
    fn default() -> Self {
        Self {
            phase: PomodoroPhase::Idle,
            running: false,
            focus_mins: 25,
            rest_mins: 5,
            remaining_secs: 25 * 60,
            total_phase_secs: 25 * 60,
            target_end: None,
            completed_sessions: 0,
            goal_text: String::new(),
            phase_ended_seq: 0,
        }
    }
}

impl PomodoroEngine {
    pub fn tick_and_snapshot(&mut self) -> PomodoroSnapshot {
        if self.running {
            if let Some(end) = self.target_end {
                let now = Instant::now();
                if now >= end {
                    match self.phase {
                        PomodoroPhase::Focus => {
                            self.completed_sessions += 1;
                            self.phase_ended_seq += 1;
                            self.phase = PomodoroPhase::Rest;
                            let dur = (self.rest_mins as u64) * 60;
                            self.total_phase_secs = dur;
                            self.remaining_secs = dur;
                            self.running = true;
                            self.target_end = Some(now + Duration::from_secs(dur));
                        }
                        PomodoroPhase::Rest => {
                            self.phase_ended_seq += 1;
                            self.phase = PomodoroPhase::Idle;
                            let dur = (self.focus_mins as u64) * 60;
                            self.total_phase_secs = dur;
                            self.remaining_secs = dur;
                            self.running = false;
                            self.target_end = None;
                        }
                        PomodoroPhase::Idle => {
                            self.running = false;
                            self.target_end = None;
                        }
                    }
                } else {
                    self.remaining_secs = end.duration_since(now).as_secs() + 1;
                    self.remaining_secs = self.remaining_secs.min(self.total_phase_secs);
                }
            }
        }

        PomodoroSnapshot {
            phase: self.phase,
            running: self.running,
            remaining_secs: self.remaining_secs,
            total_phase_secs: self.total_phase_secs,
            focus_mins: self.focus_mins,
            rest_mins: self.rest_mins,
            completed_sessions: self.completed_sessions,
            goal_text: self.goal_text.clone(),
            phase_ended_seq: self.phase_ended_seq,
        }
    }

    pub fn apply_action(&mut self, req: PomodoroActionRequest) -> PomodoroSnapshot {
        // Advance clock first so state is fresh
        let _ = self.tick_and_snapshot();

        if let Some(fm) = req.focus_mins {
            self.focus_mins = fm.clamp(5, 120);
        }
        if let Some(rm) = req.rest_mins {
            self.rest_mins = rm.clamp(1, 30);
        }
        if let Some(goal) = req.goal_text {
            self.goal_text = goal.trim().chars().take(120).collect();
        }

        let now = Instant::now();
        match req.action.as_str() {
            "start" | "resume" => {
                if self.phase == PomodoroPhase::Idle {
                    self.phase = PomodoroPhase::Focus;
                    let dur = (self.focus_mins as u64) * 60;
                    self.total_phase_secs = dur;
                    self.remaining_secs = dur;
                }
                let rem = self.remaining_secs.max(1);
                self.running = true;
                self.target_end = Some(now + Duration::from_secs(rem));
            }
            "pause" => {
                self.running = false;
                self.target_end = None;
            }
            "skip" => match self.phase {
                PomodoroPhase::Focus => {
                    self.phase = PomodoroPhase::Rest;
                    let dur = (self.rest_mins as u64) * 60;
                    self.total_phase_secs = dur;
                    self.remaining_secs = dur;
                    self.running = true;
                    self.target_end = Some(now + Duration::from_secs(dur));
                }
                PomodoroPhase::Rest => {
                    self.phase = PomodoroPhase::Focus;
                    let dur = (self.focus_mins as u64) * 60;
                    self.total_phase_secs = dur;
                    self.remaining_secs = dur;
                    self.running = false;
                    self.target_end = None;
                }
                PomodoroPhase::Idle => {
                    self.phase = PomodoroPhase::Rest;
                    let dur = (self.rest_mins as u64) * 60;
                    self.total_phase_secs = dur;
                    self.remaining_secs = dur;
                    self.running = true;
                    self.target_end = Some(now + Duration::from_secs(dur));
                }
            },
            "reset" => {
                self.phase = PomodoroPhase::Idle;
                let dur = (self.focus_mins as u64) * 60;
                self.total_phase_secs = dur;
                self.remaining_secs = dur;
                self.running = false;
                self.target_end = None;
                self.goal_text.clear();
            }
            "configure" => {
                if !self.running && self.phase == PomodoroPhase::Idle {
                    let dur = (self.focus_mins as u64) * 60;
                    self.total_phase_secs = dur;
                    self.remaining_secs = dur;
                }
            }
            "lock_in" => {
                self.phase = PomodoroPhase::Focus;
                let dur = (self.focus_mins as u64) * 60;
                self.total_phase_secs = dur;
                self.remaining_secs = dur;
                self.running = true;
                self.target_end = Some(now + Duration::from_secs(dur));
            }
            _ => {}
        }

        self.tick_and_snapshot()
    }
}

pub struct SharedState {
    pub storage: Mutex<Storage>,
    pub settings: Mutex<AppSettings>,
    pub rules: Mutex<Vec<Rule>>,
    pub pomodoro: Mutex<PomodoroEngine>,
    pub paused: AtomicBool,
    pub force_scan: AtomicBool,
    pub active_clients: AtomicUsize,
    pub ever_connected: AtomicBool,
    pub last_zero_at: Mutex<Option<Instant>>,
    pub last_external_window: Mutex<Option<WindowInfo>>,
    pub last_preview_bmp: Mutex<Option<(u64, Vec<u8>)>>,
    pub latest_snapshot: Mutex<Option<LiveSnapshot>>,
    pub live_tx: broadcast::Sender<LiveSnapshot>,
    pub shutdown_flag: AtomicBool,
    pub server_port: u16,
    pub no_auto_shutdown: bool,
}

impl SharedState {
    pub fn new(storage: Storage, server_port: u16, no_auto_shutdown: bool) -> Arc<Self> {
        let settings = storage.load_settings();
        let rules = storage.list_rules();
        let (live_tx, _) = broadcast::channel(32);

        Arc::new(Self {
            storage: Mutex::new(storage),
            settings: Mutex::new(settings),
            rules: Mutex::new(rules),
            pomodoro: Mutex::new(PomodoroEngine::default()),
            paused: AtomicBool::new(false),
            force_scan: AtomicBool::new(true),
            active_clients: AtomicUsize::new(0),
            ever_connected: AtomicBool::new(false),
            last_zero_at: Mutex::new(None),
            last_external_window: Mutex::new(None),
            last_preview_bmp: Mutex::new(None),
            latest_snapshot: Mutex::new(None),
            live_tx,
            shutdown_flag: AtomicBool::new(false),
            server_port,
            no_auto_shutdown,
        })
    }

    pub fn reload_rules(&self) {
        if let Ok(st) = self.storage.lock() {
            let fresh = st.list_rules();
            if let Ok(mut r) = self.rules.lock() {
                *r = fresh;
            }
        }
        self.force_scan.store(true, Ordering::Relaxed);
    }
}

pub fn spawn_tracker_thread(state: Arc<SharedState>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("study-tracker-loop".into())
        .spawn(move || {
            run_tracker_loop(state);
        })
        .expect("failed to spawn tracker thread")
}

fn run_tracker_loop(state: Arc<SharedState>) {
    let inspector = WindowsInspector::new();
    let ocr_engine = WindowsOcr::new();
    let mut res_mon = ResourceMonitor::new();

    let mut prev_thumb: Option<[u8; THUMB_LEN]> = None;
    let mut prev_identity: String = String::new();
    let mut cached_ocr = OcrAnalysis::default();
    let mut last_ocr_at = Instant::now() - Duration::from_secs(120);
    let mut last_tick_ts: Option<i64> = None;

    let mut total_ocr_runs: u64 = 0;
    let mut total_cache_hits: u64 = 0;
    let mut preview_seq: u64 = 0;
    let mut was_afk = false;

    // Wait briefly for initial state, then sample continuously until shutdown
    while !state.shutdown_flag.load(Ordering::Relaxed) {
        let settings = state
            .settings
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        let interval_secs = settings.sample_interval_secs.clamp(2, 10);
        let paused = state.paused.load(Ordering::Relaxed);
        let forced = state.force_scan.swap(false, Ordering::Relaxed);

        let now = Local::now();
        let now_ts = now.timestamp();
        let date_str = now.format("%Y-%m-%d").to_string();

        // Compute elapsed seconds with sleep/hibernate protection
        let delta_secs = match last_tick_ts {
            Some(prev) => {
                let raw = now_ts - prev;
                if raw <= 0 {
                    0
                } else if raw > (interval_secs as i64 * 3 + 5) {
                    // System likely slept/resumed — don't log sleep gap
                    0
                } else {
                    raw
                }
            }
            None => 0,
        };
        last_tick_ts = Some(now_ts);

        let fg_window = inspector.inspect_foreground();
        let visible_windows = inspector.inspect_visible_windows(&fg_window);
        let identity = visible_windows
            .iter()
            .map(|w| {
                format!(
                    "{}|{}|{}",
                    w.process_name.to_lowercase(),
                    w.url_domain.as_deref().unwrap_or(""),
                    w.clean_title
                )
            })
            .collect::<Vec<_>>()
            .join(" ;; ");
        let window_changed = identity != prev_identity;

        let rules = state
            .rules
            .lock()
            .map(|r| r.clone())
            .unwrap_or_default();

        let is_self_tab = fg_window.window_title.to_lowercase().contains("studypulse")
            || fg_window
                .url_full
                .as_deref()
                .map(|u| {
                    u.contains(&format!("127.0.0.1:{}", state.server_port))
                        || u.contains(&format!("localhost:{}", state.server_port))
                })
                .unwrap_or(false);

        let is_shell_flyout = is_transient_shell_noise(&fg_window);

        let mut visual = VisualMetrics::default();
        let mut ocr_for_tick = cached_ocr.clone();
        ocr_for_tick.reused_cache = true;

        if paused {
            if let Ok(mut pv) = state.last_preview_bmp.lock() {
                *pv = None;
            }
        }

        // Only skip capture if StudyPulse is the ONLY visible window or user is paused/AFK
        let has_other_visible = visible_windows.iter().any(|w| {
            let tl = w.window_title.to_lowercase();
            !tl.contains("studypulse")
                && !w
                    .url_full
                    .as_deref()
                    .map(|u| {
                        u.contains(&format!("127.0.0.1:{}", state.server_port))
                            || u.contains(&format!("localhost:{}", state.server_port))
                    })
                    .unwrap_or(false)
        });
        let any_visible_browser = visible_windows.iter().any(|w| w.is_browser);

        if !paused
            && (!is_self_tab || has_other_visible)
            && !is_shell_flyout
            && fg_window.idle_secs < settings.idle_timeout_secs
        {
            if let Some(frame) = capture_fullscreen_bgra(fg_window.rect, 1280, any_visible_browser) {
                let (frame_delta, center_motion) =
                    compute_thumbnail_deltas(prev_thumb.as_ref(), &frame.thumb);
                visual = analyze_visual_features(&frame, frame_delta, center_motion);

                let screen_changed = frame_delta >= 0.012;
                let heartbeat_due = last_ocr_at.elapsed() >= Duration::from_secs(45);

                if forced || window_changed || screen_changed || preview_seq == 0 {
                    let bmp = encode_preview_bmp(&frame, 480);
                    if !bmp.is_empty() {
                        preview_seq += 1;
                        if let Ok(mut pv) = state.last_preview_bmp.lock() {
                            *pv = Some((preview_seq, bmp));
                        }
                    }
                }

                if settings.ocr_enabled
                    && ocr_engine.is_available()
                    && (forced || window_changed || screen_changed || heartbeat_due)
                {
                    let fresh_ocr = ocr_engine.recognize(&frame);
                    total_ocr_runs += 1;
                    last_ocr_at = Instant::now();
                    cached_ocr = fresh_ocr.clone();
                    ocr_for_tick = fresh_ocr;
                } else {
                    total_cache_hits += 1;
                    if window_changed {
                        cached_ocr = OcrAnalysis::default();
                        ocr_for_tick = OcrAnalysis::default();
                    }
                }

                prev_thumb = Some(frame.thumb);
            }
        } else if window_changed {
            cached_ocr = OcrAnalysis::default();
            ocr_for_tick = OcrAnalysis::default();
            prev_thumb = None;
        }
        prev_identity = identity;

        let pomo_snap = state
            .pomodoro
            .lock()
            .map(|mut p| p.tick_and_snapshot())
            .unwrap_or_else(|_| PomodoroEngine::default().tick_and_snapshot());
        let pomodoro_is_rest = pomo_snap.phase == PomodoroPhase::Rest && pomo_snap.running;

        let (deciding_win, classification) = if paused {
            (
                fg_window.clone(),
                ClassificationResult {
                    state: FocusState::Neutral,
                    category: TopicCategory::SystemIdle,
                    category_label: "Paused".into(),
                    confidence: 100,
                    study_score: 0.0,
                    distract_score: 0.0,
                    summary: "Tracking is paused".into(),
                    signals: vec![],
                    ocr_preview: String::new(),
                    ocr_word_count: 0,
                    ocr_ms: 0,
                    visual,
                    reused_cache: true,
                },
            )
        } else {
            classify_screen(
                &fg_window,
                &visible_windows,
                &ocr_for_tick,
                &visual,
                &rules,
                &settings,
                state.server_port,
                pomodoro_is_rest,
            )
        };

        if classification.category != TopicCategory::TrackerUi
            && !is_shell_flyout
            && !deciding_win.process_name.is_empty()
        {
            if let Ok(mut ext) = state.last_external_window.lock() {
                *ext = Some(deciding_win.clone());
            }
        }

        let is_afk_now = !paused && fg_window.idle_secs >= settings.idle_timeout_secs;

        // Persist to SQLite if active, not paused, and not a transient Windows taskbar flyout
        let (today_study, today_dist, today_neutral, today_idle, cur_streak) =
            if let Ok(st) = state.storage.lock() {
                if is_afk_now && !was_afk {
                    let idle_since = now_ts - (fg_window.idle_secs as i64);
                    let _ = st.backfill_afk_window(&date_str, idle_since, now_ts);
                }
                if !paused && delta_secs > 0 && !is_shell_flyout {
                    let _ = st.record_sample(
                        now_ts,
                        &date_str,
                        delta_secs,
                        &deciding_win,
                        &classification,
                    );
                }
                st.get_day_totals_fast(&date_str)
            } else {
                (0, 0, 0, 0, 0)
            };
        was_afk = is_afk_now;

        let (ram_mb, cpu_percent) = res_mon.sample();
        let last_ext = state.last_external_window.lock().ok().and_then(|g| g.clone());
        let snapshot = LiveSnapshot {
            timestamp: now_ts,
            date: date_str,
            paused,
            active_clients: state.active_clients.load(Ordering::Relaxed),
            window: deciding_win,
            last_external_window: last_ext,
            classification,
            pomodoro: pomo_snap,
            today_study_secs: today_study,
            today_distracted_secs: today_dist,
            today_neutral_secs: today_neutral,
            today_idle_secs: today_idle,
            today_focus_score: compute_focus_score(today_study, today_dist),
            current_streak_secs: cur_streak,
            preview_version: if paused { 0 } else { preview_seq },
            process_stats: ProcessStats {
                ram_mb,
                cpu_percent,
                total_ocr_runs,
                total_cache_hits,
                ocr_available: ocr_engine.is_available(),
            },
        };

        if let Ok(mut latest) = state.latest_snapshot.lock() {
            *latest = Some(snapshot.clone());
        }
        let _ = state.live_tx.send(snapshot);

        // Interruptible sleep in 200ms slices so shutdown & force_scan feel instant!
        let wake_at = Instant::now() + Duration::from_secs(interval_secs);
        while Instant::now() < wake_at {
            if state.shutdown_flag.load(Ordering::Relaxed)
                || state.force_scan.load(Ordering::Relaxed)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    // Flush SQLite cleanly before thread exit
    if let Ok(st) = state.storage.lock() {
        st.flush();
    }
}

fn is_transient_shell_noise(w: &WindowInfo) -> bool {
    let p = w.process_name.to_lowercase();
    let t = w.window_title.to_lowercase();
    if matches!(
        p.as_str(),
        "searchhost.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "textinputhost.exe"
            | "lockapp.exe"
    ) {
        return true;
    }
    if p == "explorer.exe"
        && (t.contains("taskbar")
            || t.contains("flyout")
            || t == "task switching"
            || t == "program manager"
            || t == "popuphost"
            || t.is_empty())
    {
        return true;
    }
    false
}
