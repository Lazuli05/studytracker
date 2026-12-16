use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusState {
    Studying,
    Distracted,
    Neutral,
    Idle,
}

impl FocusState {
    pub fn as_str(&self) -> &'static str {
        match self {
            FocusState::Studying => "studying",
            FocusState::Distracted => "distracted",
            FocusState::Neutral => "neutral",
            FocusState::Idle => "idle",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "studying" => FocusState::Studying,
            "distracted" => FocusState::Distracted,
            "idle" => FocusState::Idle,
            _ => FocusState::Neutral,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicCategory {
    Coding,
    MathPhysics,
    EngineeringCad,
    NotesReading,
    LecturesResearch,
    Communication,
    MediaVideo,
    SocialGaming,
    BrowserOther,
    TrackerUi,
    SystemIdle,
}

impl TopicCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            TopicCategory::Coding => "coding",
            TopicCategory::MathPhysics => "math_physics",
            TopicCategory::EngineeringCad => "engineering_cad",
            TopicCategory::NotesReading => "notes_reading",
            TopicCategory::LecturesResearch => "lectures_research",
            TopicCategory::Communication => "communication",
            TopicCategory::MediaVideo => "media_video",
            TopicCategory::SocialGaming => "social_gaming",
            TopicCategory::BrowserOther => "browser_other",
            TopicCategory::TrackerUi => "tracker_ui",
            TopicCategory::SystemIdle => "system_idle",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            TopicCategory::Coding => "Coding & CS",
            TopicCategory::MathPhysics => "Math & Physics",
            TopicCategory::EngineeringCad => "Engineering & CAD",
            TopicCategory::NotesReading => "Notes & Reading",
            TopicCategory::LecturesResearch => "Lectures & Research",
            TopicCategory::Communication => "Communication",
            TopicCategory::MediaVideo => "Video & Media",
            TopicCategory::SocialGaming => "Social & Gaming",
            TopicCategory::BrowserOther => "General Browsing",
            TopicCategory::TrackerUi => "Study Dashboard",
            TopicCategory::SystemIdle => "Idle / System",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "coding" => TopicCategory::Coding,
            "math_physics" => TopicCategory::MathPhysics,
            "engineering_cad" => TopicCategory::EngineeringCad,
            "notes_reading" => TopicCategory::NotesReading,
            "lectures_research" => TopicCategory::LecturesResearch,
            "communication" => TopicCategory::Communication,
            "media_video" => TopicCategory::MediaVideo,
            "social_gaming" => TopicCategory::SocialGaming,
            "tracker_ui" => TopicCategory::TrackerUi,
            "system_idle" => TopicCategory::SystemIdle,
            _ => TopicCategory::BrowserOther,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub process_name: String,
    pub process_path: String,
    pub window_title: String,
    pub clean_title: String,
    pub is_browser: bool,
    pub url_full: Option<String>,
    pub url_domain: Option<String>,
    pub url_path: Option<String>,
    pub idle_secs: u64,
    pub rect: [i32; 4], // left, top, right, bottom
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VisualMetrics {
    pub frame_delta: f32,
    pub center_motion: f32,
    pub high_sat_ratio: f32,
    pub bimodal_contrast: f32,
    pub dark_ratio: f32,
    pub light_ratio: f32,
    pub edge_density: f32,
    pub axis_aligned_ratio: f32,
    pub capture_ms: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OcrAnalysis {
    pub text: String,
    pub preview: String,
    pub line_count: u32,
    pub word_count: u32,
    pub text_coverage: f32,
    pub ocr_ms: u32,
    pub reused_cache: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceSignal {
    pub source: String, // "rule", "app", "url", "ocr", "cv", "idle"
    pub label: String,
    pub impact: f32, // positive = study, negative = distracted
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassificationResult {
    pub state: FocusState,
    pub category: TopicCategory,
    pub category_label: String,
    pub confidence: u8, // 0..100
    pub study_score: f32,
    pub distract_score: f32,
    pub summary: String,
    pub signals: Vec<EvidenceSignal>,
    pub ocr_preview: String,
    pub ocr_word_count: u32,
    pub ocr_ms: u32,
    pub visual: VisualMetrics,
    pub reused_cache: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    pub id: i64,
    pub match_type: String, // "app" | "domain" | "keyword"
    pub pattern: String,
    pub forced_state: FocusState,
    pub forced_category: Option<TopicCategory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewRuleRequest {
    pub match_type: String,
    pub pattern: String,
    pub forced_state: FocusState,
    pub forced_category: Option<TopicCategory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub daily_goal_minutes: u32,
    pub idle_timeout_secs: u64,
    pub sample_interval_secs: u64,
    pub ocr_enabled: bool,
    pub custom_study_keywords: Vec<String>,
    pub custom_distract_keywords: Vec<String>,
    pub shutdown_grace_secs: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            daily_goal_minutes: 180, // 3 hours default
            idle_timeout_secs: 240,
            sample_interval_secs: 3,
            ocr_enabled: true,
            custom_study_keywords: vec![
                "homework".into(),
                "problem set".into(),
                "midterm".into(),
                "lab report".into(),
                "lecture".into(),
            ],
            custom_distract_keywords: vec![],
            shutdown_grace_secs: 5,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProcessStats {
    pub ram_mb: f32,
    pub cpu_percent: f32,
    pub total_ocr_runs: u64,
    pub total_cache_hits: u64,
    pub ocr_available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PomodoroPhase {
    Idle,
    Focus,
    Rest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PomodoroSnapshot {
    pub phase: PomodoroPhase,
    pub running: bool,
    pub remaining_secs: u64,
    pub total_phase_secs: u64,
    pub focus_mins: u32,
    pub rest_mins: u32,
    pub completed_sessions: u32,
    pub goal_text: String,
    pub phase_ended_seq: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PomodoroActionRequest {
    pub action: String, // "start" | "pause" | "resume" | "skip" | "reset" | "configure" | "lock_in"
    pub focus_mins: Option<u32>,
    pub rest_mins: Option<u32>,
    pub goal_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveSnapshot {
    pub timestamp: i64,
    pub date: String,
    pub paused: bool,
    pub active_clients: usize,
    pub window: WindowInfo,
    pub last_external_window: Option<WindowInfo>,
    pub classification: ClassificationResult,
    pub pomodoro: PomodoroSnapshot,
    pub today_study_secs: i64,
    pub today_distracted_secs: i64,
    pub today_neutral_secs: i64,
    pub today_idle_secs: i64,
    pub today_focus_score: u8,
    pub current_streak_secs: i64,
    pub preview_version: u64,
    pub process_stats: ProcessStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineBlock {
    pub id: i64,
    pub start_ts: i64,
    pub end_ts: i64,
    pub duration_secs: i64,
    pub state: FocusState,
    pub category: TopicCategory,
    pub category_label: String,
    pub confidence: u8,
    pub process_name: String,
    pub title: String,
    pub url_domain: Option<String>,
    pub summary: String,
    pub ocr_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedSource {
    pub name: String,
    pub match_type: String, // "app" | "domain"
    pub pattern: String,
    pub category_label: String,
    pub duration_secs: i64,
    pub state: FocusState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopicStat {
    pub category: TopicCategory,
    pub label: String,
    pub state: FocusState,
    pub duration_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaySummary {
    pub date: String,
    pub study_secs: i64,
    pub distracted_secs: i64,
    pub neutral_secs: i64,
    pub idle_secs: i64,
    pub focus_score: u8,
    pub daily_goal_secs: i64,
    pub longest_streak_secs: i64,
    pub current_streak_secs: i64,
    pub deep_work_sessions: u32,
    pub distraction_switches: u32,
    pub topics: Vec<TopicStat>,
    pub top_study_sources: Vec<RankedSource>,
    pub top_distractions: Vec<RankedSource>,
    pub timeline: Vec<TimelineBlock>,
    pub recent_blocks: Vec<TimelineBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeekDayStat {
    pub date: String,
    pub label: String,
    pub study_secs: i64,
    pub distracted_secs: i64,
    pub focus_score: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeekSummary {
    pub days: Vec<WeekDayStat>,
    pub total_study_secs: i64,
    pub total_distracted_secs: i64,
    pub avg_focus_score: u8,
}
