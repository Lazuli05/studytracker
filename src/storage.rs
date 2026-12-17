use std::collections::HashMap;
use std::path::Path;

use chrono::{Duration, Local, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{
    AppSettings, ClassificationResult, DaySummary, FocusState, NewRuleRequest, RankedSource, Rule,
    TimelineBlock, TopicCategory, TopicStat, WeekDayStat, WeekSummary, WindowInfo,
};

pub struct Storage {
    conn: Connection,
}

impl Storage {
    pub fn open(db_path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;

            CREATE TABLE IF NOT EXISTS activity_blocks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                date TEXT NOT NULL,
                start_ts INTEGER NOT NULL,
                end_ts INTEGER NOT NULL,
                duration_secs INTEGER NOT NULL,
                state TEXT NOT NULL,
                category TEXT NOT NULL,
                confidence INTEGER NOT NULL,
                process_name TEXT NOT NULL,
                title TEXT NOT NULL,
                url_domain TEXT,
                summary TEXT NOT NULL,
                ocr_preview TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_blocks_date_start ON activity_blocks(date, start_ts);

            CREATE TABLE IF NOT EXISTS rules (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                match_type TEXT NOT NULL,
                pattern TEXT NOT NULL,
                forced_state TEXT NOT NULL,
                forced_category TEXT,
                UNIQUE(match_type, pattern)
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;

        let storage = Self { conn };
        storage.apply_all_rules_retroactively();
        Ok(storage)
    }

    pub fn load_settings(&self) -> AppSettings {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'app_settings'",
                [],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();

        raw.and_then(|s| serde_json::from_str::<AppSettings>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) -> rusqlite::Result<()> {
        let json = serde_json::to_string(settings).unwrap_or_else(|_| "{}".into());
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES ('app_settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![json],
        )?;
        Ok(())
    }

    pub fn list_rules(&self) -> Vec<Rule> {
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, match_type, pattern, forced_state, forced_category FROM rules ORDER BY id DESC",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            let forced_state_s: String = row.get(3)?;
            let forced_cat_s: Option<String> = row.get(4)?;
            Ok(Rule {
                id: row.get(0)?,
                match_type: row.get(1)?,
                pattern: row.get(2)?,
                forced_state: FocusState::from_str(&forced_state_s),
                forced_category: forced_cat_s.as_deref().map(TopicCategory::from_str),
            })
        });
        match rows {
            Ok(iter) => iter.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn upsert_rule(&self, req: &NewRuleRequest) -> rusqlite::Result<Rule> {
        let pat = req.pattern.trim().to_lowercase();
        let mt = req.match_type.trim().to_lowercase();
        let cat_s = req.forced_category.map(|c| c.as_str().to_string());
        self.conn.execute(
            "INSERT INTO rules (match_type, pattern, forced_state, forced_category)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(match_type, pattern) DO UPDATE SET
               forced_state = excluded.forced_state,
               forced_category = excluded.forced_category",
            params![mt, pat, req.forced_state.as_str(), cat_s],
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM rules WHERE match_type = ?1 AND pattern = ?2",
            params![mt, pat],
            |row| row.get(0),
        )?;
        Ok(Rule {
            id,
            match_type: mt,
            pattern: pat,
            forced_state: req.forced_state,
            forced_category: req.forced_category,
        })
    }

    pub fn delete_rule(&self, id: i64) -> rusqlite::Result<usize> {
        self.conn.execute("DELETE FROM rules WHERE id = ?1", params![id])
    }

    /// Retroactively reclassifies existing recorded blocks matching a pinned rule so clicking
    /// "Mark Distracted" / "Pin Studying" updates the dashboard immediately.
    pub fn apply_rule_retroactively(&self, rule: &Rule) -> rusqlite::Result<usize> {
        let pat = rule.pattern.trim().to_lowercase();
        if pat.is_empty() {
            return Ok(0);
        }
        let cat = rule.forced_category.unwrap_or_else(|| match rule.forced_state {
            FocusState::Studying => TopicCategory::NotesReading,
            FocusState::Distracted => TopicCategory::SocialGaming,
            FocusState::Neutral => TopicCategory::BrowserOther,
            FocusState::Idle => TopicCategory::SystemIdle,
        });
        let summary = format!("Matched pinned {} rule: '{}'", rule.match_type, pat);

        let updated = match rule.match_type.as_str() {
            "app" => {
                let no_exe = pat.trim_end_matches(".exe");
                let with_exe = format!("{}.exe", no_exe);
                self.conn.execute(
                    "UPDATE activity_blocks
                     SET state = ?1, category = ?2, confidence = 100, summary = ?3
                     WHERE LOWER(process_name) = ?4 OR LOWER(process_name) = ?5",
                    params![rule.forced_state.as_str(), cat.as_str(), summary, with_exe, no_exe],
                )?
            }
            "domain" => {
                let sub_like = format!("%.{}", pat);
                self.conn.execute(
                    "UPDATE activity_blocks
                     SET state = ?1, category = ?2, confidence = 100, summary = ?3
                     WHERE LOWER(COALESCE(url_domain, '')) = ?4
                        OR LOWER(COALESCE(url_domain, '')) LIKE ?5",
                    params![rule.forced_state.as_str(), cat.as_str(), summary, pat, sub_like],
                )?
            }
            "keyword" => {
                let like = format!("%{}%", pat);
                self.conn.execute(
                    "UPDATE activity_blocks
                     SET state = ?1, category = ?2, confidence = 100, summary = ?3
                     WHERE LOWER(title) LIKE ?4 OR LOWER(ocr_preview) LIKE ?4",
                    params![rule.forced_state.as_str(), cat.as_str(), summary, like],
                )?
            }
            _ => 0,
        };
        Ok(updated)
    }

    pub fn apply_all_rules_retroactively(&self) {
        for r in self.list_rules() {
            let _ = self.apply_rule_retroactively(&r);
        }
    }

    /// When mouse inactivity crosses the AFK threshold (e.g. 4 minutes), retroactively marks
    /// the preceding idle stretch `[idle_since_ts .. now_ts]` as AFK (`idle`) so walking away
    /// never gifts 4 free minutes of fake studying.
    pub fn backfill_afk_window(
        &self,
        date: &str,
        idle_since_ts: i64,
        now_ts: i64,
    ) -> rusqlite::Result<usize> {
        if idle_since_ts >= now_ts {
            return Ok(0);
        }

        let mut rows_to_fix = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, start_ts, end_ts, duration_secs, process_name, title, url_domain
                 FROM activity_blocks
                 WHERE date = ?1
                   AND end_ts > ?2
                   AND start_ts < ?3
                   AND state != 'idle'
                   AND category != 'tracker_ui'
                 ORDER BY start_ts ASC",
            )?;
            let mapped = stmt.query_map(params![date, idle_since_ts, now_ts], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })?;
            for r in mapped.flatten() {
                rows_to_fix.push(r);
            }
        }

        let summary = "AFK — no mouse input for 4+ min";
        let mut modified = 0usize;

        for (id, start_ts, end_ts, duration_secs, proc_name, title, url_domain) in rows_to_fix {
            if start_ts >= idle_since_ts {
                self.conn.execute(
                    "UPDATE activity_blocks
                     SET state = 'idle', category = 'system_idle', confidence = 99, summary = ?1, ocr_preview = ''
                     WHERE id = ?2",
                    params![summary, id],
                )?;
                modified += 1;
            } else {
                // Split block at idle_since_ts: active prefix stays, AFK tail becomes idle
                let afk_secs = (end_ts - idle_since_ts).clamp(1, duration_secs);
                let active_secs = (duration_secs - afk_secs).max(0);
                if active_secs <= 0 {
                    self.conn.execute(
                        "UPDATE activity_blocks
                         SET state = 'idle', category = 'system_idle', confidence = 99, summary = ?1, ocr_preview = ''
                         WHERE id = ?2",
                        params![summary, id],
                    )?;
                } else {
                    self.conn.execute(
                        "UPDATE activity_blocks
                         SET end_ts = ?1, duration_secs = ?2
                         WHERE id = ?3",
                        params![idle_since_ts, active_secs, id],
                    )?;
                    self.conn.execute(
                        "INSERT INTO activity_blocks
                         (date, start_ts, end_ts, duration_secs, state, category, confidence, process_name, title, url_domain, summary, ocr_preview)
                         VALUES (?1, ?2, ?3, ?4, 'idle', 'system_idle', 99, ?5, ?6, ?7, ?8, '')",
                        params![date, idle_since_ts, end_ts, afk_secs, proc_name, title, url_domain, summary],
                    )?;
                }
                modified += 1;
            }
        }

        Ok(modified)
    }

    /// Records a sampled tick, coalescing into the latest contiguous block if the activity matches.
    pub fn record_sample(
        &self,
        now_ts: i64,
        date: &str,
        delta_secs: i64,
        window: &WindowInfo,
        cls: &ClassificationResult,
    ) -> rusqlite::Result<()> {
        if delta_secs <= 0 {
            return Ok(());
        }

        let clean_title = if window.clean_title.is_empty() {
            window.process_name.clone()
        } else {
            window.clean_title.chars().take(160).collect()
        };

        // Check if the most recent block on this date matches and is contiguous (within 15s)
        let last: Option<(i64, i64, String, String, String, Option<String>, String)> = self
            .conn
            .query_row(
                "SELECT id, end_ts, state, category, process_name, url_domain, title
                 FROM activity_blocks
                 WHERE date = ?1
                 ORDER BY id DESC LIMIT 1",
                params![date],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .optional()?;

        if let Some((last_id, last_end, l_state, l_cat, l_proc, l_dom, l_title)) = last {
            let gap = now_ts - last_end;
            let same_identity = l_state == cls.state.as_str()
                && l_cat == cls.category.as_str()
                && l_proc.eq_ignore_ascii_case(&window.process_name)
                && l_dom == window.url_domain
                && (l_title == clean_title || cls.state == FocusState::Idle);

            if same_identity && gap >= 0 && gap <= 20 {
                self.conn.execute(
                    "UPDATE activity_blocks
                     SET end_ts = ?1,
                         duration_secs = duration_secs + ?2,
                         confidence = ?3,
                         summary = ?4,
                         ocr_preview = CASE WHEN ?5 != '' THEN ?5 ELSE ocr_preview END
                     WHERE id = ?6",
                    params![
                        now_ts,
                        delta_secs,
                        cls.confidence as i64,
                        cls.summary,
                        cls.ocr_preview,
                        last_id
                    ],
                )?;
                return Ok(());
            }
        }

        let start_ts = now_ts - delta_secs;
        self.conn.execute(
            "INSERT INTO activity_blocks
             (date, start_ts, end_ts, duration_secs, state, category, confidence, process_name, title, url_domain, summary, ocr_preview)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                date,
                start_ts,
                now_ts,
                delta_secs,
                cls.state.as_str(),
                cls.category.as_str(),
                cls.confidence as i64,
                window.process_name,
                clean_title,
                window.url_domain,
                cls.summary,
                cls.ocr_preview,
            ],
        )?;
        Ok(())
    }

    pub fn get_day_totals_fast(&self, date: &str) -> (i64, i64, i64, i64, i64) {
        let mut study = 0i64;
        let mut distracted = 0i64;
        let mut neutral = 0i64;
        let mut idle = 0i64;

        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT state, SUM(duration_secs) FROM activity_blocks WHERE date = ?1 GROUP BY state",
        ) {
            if let Ok(rows) = stmt.query_map(params![date], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            }) {
                for (st, secs) in rows.flatten() {
                    match st.as_str() {
                        "studying" => study = secs,
                        "distracted" => distracted = secs,
                        "idle" => idle = secs,
                        _ => neutral = secs,
                    }
                }
            }
        }

        // Compute current unbroken studying streak from latest blocks backwards
        let mut cur_streak = 0i64;
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT state, category, duration_secs FROM activity_blocks WHERE date = ?1 ORDER BY id DESC LIMIT 40",
        ) {
            if let Ok(rows) = stmt.query_map(params![date], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            }) {
                for (st, cat, dur) in rows.flatten() {
                    if st == "studying" {
                        cur_streak += dur;
                    } else if cat == "tracker_ui" || (st == "neutral" && dur <= 30) {
                        // Brief glance at dashboard or file explorer doesn't break streak
                        continue;
                    } else {
                        break;
                    }
                }
            }
        }

        (study, distracted, neutral, idle, cur_streak)
    }

    pub fn get_day_summary(&self, date: &str, settings: &AppSettings) -> DaySummary {
        let mut blocks = Vec::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, start_ts, end_ts, duration_secs, state, category, confidence,
                    process_name, title, url_domain, summary, ocr_preview
             FROM activity_blocks
             WHERE date = ?1
             ORDER BY start_ts ASC",
        ) {
            if let Ok(rows) = stmt.query_map(params![date], |row| {
                let state_s: String = row.get(4)?;
                let cat_s: String = row.get(5)?;
                let cat = TopicCategory::from_str(&cat_s);
                Ok(TimelineBlock {
                    id: row.get(0)?,
                    start_ts: row.get(1)?,
                    end_ts: row.get(2)?,
                    duration_secs: row.get(3)?,
                    state: FocusState::from_str(&state_s),
                    category: cat,
                    category_label: cat.display_name().into(),
                    confidence: row.get::<_, i64>(6)?.clamp(0, 100) as u8,
                    process_name: row.get(7)?,
                    title: row.get(8)?,
                    url_domain: row.get(9)?,
                    summary: row.get(10)?,
                    ocr_preview: row.get(11)?,
                })
            }) {
                blocks = rows.filter_map(Result::ok).collect();
            }
        }

        let mut study_secs = 0i64;
        let mut distracted_secs = 0i64;
        let mut neutral_secs = 0i64;
        let mut idle_secs = 0i64;

        let mut topic_map: HashMap<(TopicCategory, FocusState), i64> = HashMap::new();
        let mut study_src_map: HashMap<(String, String, String), (i64, String)> = HashMap::new();
        let mut distract_src_map: HashMap<(String, String, String), (i64, String)> = HashMap::new();

        let mut longest_streak = 0i64;
        let mut running_streak = 0i64;
        let mut deep_work_sessions = 0u32;
        let mut distraction_switches = 0u32;
        let mut prev_major_state: Option<FocusState> = None;

        for b in &blocks {
            match b.state {
                FocusState::Studying => {
                    study_secs += b.duration_secs;
                    running_streak += b.duration_secs;
                    if running_streak > longest_streak {
                        longest_streak = running_streak;
                    }
                    prev_major_state = Some(FocusState::Studying);
                }
                FocusState::Distracted => {
                    distracted_secs += b.duration_secs;
                    if running_streak >= 15 * 60 {
                        deep_work_sessions += 1;
                    }
                    running_streak = 0;
                    if prev_major_state != Some(FocusState::Distracted) && b.duration_secs >= 6 {
                        distraction_switches += 1;
                    }
                    prev_major_state = Some(FocusState::Distracted);
                }
                FocusState::Neutral => {
                    neutral_secs += b.duration_secs;
                    if b.category != TopicCategory::TrackerUi && b.duration_secs > 45 {
                        if running_streak >= 15 * 60 {
                            deep_work_sessions += 1;
                        }
                        running_streak = 0;
                    }
                }
                FocusState::Idle => {
                    idle_secs += b.duration_secs;
                    if running_streak >= 15 * 60 {
                        deep_work_sessions += 1;
                    }
                    running_streak = 0;
                    prev_major_state = Some(FocusState::Idle);
                }
            }

            if b.category != TopicCategory::TrackerUi && b.state != FocusState::Idle {
                *topic_map.entry((b.category, b.state)).or_insert(0) += b.duration_secs;
            }

            let (src_name, match_type, pattern) = if let Some(dom) = &b.url_domain {
                if !dom.is_empty() {
                    (dom.clone(), "domain".to_string(), dom.clone())
                } else {
                    (b.process_name.clone(), "app".to_string(), b.process_name.clone())
                }
            } else {
                (b.process_name.clone(), "app".to_string(), b.process_name.clone())
            };

            if b.state == FocusState::Studying && !src_name.is_empty() {
                let entry = study_src_map
                    .entry((src_name, match_type, pattern))
                    .or_insert_with(|| (0, b.category_label.clone()));
                entry.0 += b.duration_secs;
            } else if b.state == FocusState::Distracted && !src_name.is_empty() {
                let entry = distract_src_map
                    .entry((src_name, match_type, pattern))
                    .or_insert_with(|| (0, b.category_label.clone()));
                entry.0 += b.duration_secs;
            }
        }
        if running_streak >= 15 * 60 {
            deep_work_sessions += 1;
        }

        let focus_score = compute_focus_score(study_secs, distracted_secs);

        let mut topics: Vec<TopicStat> = topic_map
            .into_iter()
            .map(|((category, state), duration_secs)| TopicStat {
                category,
                label: category.display_name().into(),
                state,
                duration_secs,
            })
            .collect();
        topics.sort_by(|a, b| b.duration_secs.cmp(&a.duration_secs));

        let mut top_study_sources: Vec<RankedSource> = study_src_map
            .into_iter()
            .map(|((name, match_type, pattern), (duration_secs, category_label))| RankedSource {
                name,
                match_type,
                pattern,
                category_label,
                duration_secs,
                state: FocusState::Studying,
            })
            .collect();
        top_study_sources.sort_by(|a, b| b.duration_secs.cmp(&a.duration_secs));
        top_study_sources.truncate(8);

        let mut top_distractions: Vec<RankedSource> = distract_src_map
            .into_iter()
            .map(|((name, match_type, pattern), (duration_secs, category_label))| RankedSource {
                name,
                match_type,
                pattern,
                category_label,
                duration_secs,
                state: FocusState::Distracted,
            })
            .collect();
        top_distractions.sort_by(|a, b| b.duration_secs.cmp(&a.duration_secs));
        top_distractions.truncate(8);

        let mut recent_blocks: Vec<TimelineBlock> = blocks
            .iter()
            .rev()
            .filter(|b| b.category != TopicCategory::TrackerUi)
            .take(30)
            .cloned()
            .collect();
        if recent_blocks.is_empty() {
            recent_blocks = blocks.iter().rev().take(15).cloned().collect();
        }

        DaySummary {
            date: date.to_string(),
            study_secs,
            distracted_secs,
            neutral_secs,
            idle_secs,
            focus_score,
            daily_goal_secs: (settings.daily_goal_minutes as i64) * 60,
            longest_streak_secs: longest_streak,
            current_streak_secs: running_streak,
            deep_work_sessions,
            distraction_switches,
            topics,
            top_study_sources,
            top_distractions,
            timeline: blocks,
            recent_blocks,
        }
    }

    pub fn get_week_summary(&self, end_date_str: &str) -> WeekSummary {
        let end_date = NaiveDate::parse_from_str(end_date_str, "%Y-%m-%d")
            .unwrap_or_else(|_| Local::now().date_naive());

        let mut days = Vec::with_capacity(7);
        let mut total_study = 0i64;
        let mut total_distracted = 0i64;

        for offset in (0..7).rev() {
            let d = end_date - Duration::days(offset);
            let d_str = d.format("%Y-%m-%d").to_string();
            let label = d.format("%a").to_string();
            let (study, dist, _, _, _) = self.get_day_totals_fast(&d_str);
            total_study += study;
            total_distracted += dist;
            days.push(WeekDayStat {
                date: d_str,
                label,
                study_secs: study,
                distracted_secs: dist,
                focus_score: compute_focus_score(study, dist),
            });
        }

        WeekSummary {
            days,
            total_study_secs: total_study,
            total_distracted_secs: total_distracted,
            avg_focus_score: compute_focus_score(total_study, total_distracted),
        }
    }

    pub fn export_day_csv(&self, date: &str) -> String {
        let mut out = String::from(
            "start_ts,end_ts,duration_secs,state,category,confidence,process_name,url_domain,title,summary\n",
        );
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT start_ts, end_ts, duration_secs, state, category, confidence,
                    process_name, COALESCE(url_domain, ''), title, summary
             FROM activity_blocks
             WHERE date = ?1
             ORDER BY start_ts ASC",
        ) {
            if let Ok(rows) = stmt.query_map(params![date], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                ))
            }) {
                for r in rows.flatten() {
                    out.push_str(&format!(
                        "{},{},{},{},{},{},{},{},{},{}\n",
                        r.0,
                        r.1,
                        r.2,
                        csv_esc(&r.3),
                        csv_esc(&r.4),
                        r.5,
                        csv_esc(&r.6),
                        csv_esc(&r.7),
                        csv_esc(&r.8),
                        csv_esc(&r.9),
                    ));
                }
            }
        }
        out
    }

    pub fn flush(&self) {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
}

pub fn compute_focus_score(study_secs: i64, distracted_secs: i64) -> u8 {
    let denom = study_secs + distracted_secs;
    if denom <= 0 {
        100
    } else {
        (((study_secs as f64 / denom as f64) * 100.0).round() as i64).clamp(0, 100) as u8
    }
}

fn csv_esc(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::VisualMetrics;

    #[test]
    fn afk_backfill_splits_active_block_cleanly() {
        let tmp = std::env::temp_dir().join(format!("studypulse_afk_test_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let st = Storage::open(&tmp).unwrap();

        let win = WindowInfo {
            process_name: "firefox.exe".into(),
            clean_title: "Chapter 4 Reading Notes".into(),
            ..Default::default()
        };
        let cls = ClassificationResult {
            state: FocusState::Studying,
            category: TopicCategory::NotesReading,
            category_label: "Notes & Reading".into(),
            confidence: 90,
            study_score: 4.0,
            distract_score: 0.0,
            summary: "Studying Chapter 4 Reading Notes".into(),
            signals: vec![],
            ocr_preview: String::new(),
            ocr_word_count: 50,
            ocr_ms: 10,
            visual: VisualMetrics::default(),
            reused_cache: false,
        };

        // Record 540s (9 min: 5 min active + 4 min without mouse input) from ts=1000..1540
        st.record_sample(1540, "2026-12-15", 540, &win, &cls).unwrap();
        // Now mouse has been idle for 240s (since ts=1300)
        let modified = st.backfill_afk_window("2026-12-15", 1300, 1540).unwrap();
        assert_eq!(modified, 1);

        let (study, _dist, _neutral, idle, _streak) = st.get_day_totals_fast("2026-12-15");
        assert_eq!(study, 300, "Expected 5 min (300s) active studying kept");
        assert_eq!(idle, 240, "Expected 4 min (240s) AFK stretch backfilled to idle");

        let _ = std::fs::remove_file(&tmp);
    }
}

