use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutRule {
    pub trigger: String,
    pub expansion: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgramRule {
    pub id: String,
    pub label: String,
    pub exe: String,
    pub subtitle: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub paused: bool,
    pub mode: String, // "careful" | "balance" | "bold"
    pub fix_typos: bool,
    pub fix_layout: bool,
    pub fix_spaces: bool,
    pub cursor_hints: bool,
    pub hint_key: String,
    pub hint_delay_ms: u32,
    pub hint_min_len: u32,

    // Знаки и заглавные (7 правил из видео)
    pub rule_names_cities: bool,
    pub rule_sentence_start: bool,
    pub rule_double_caps: bool,
    pub rule_commas: bool,
    pub rule_endings: bool,
    pub rule_yo: bool,
    pub rule_repeat_word: bool,

    // Отмена и подтверждение
    pub double_shift_undo: bool,

    // Мои слова и сокращения
    pub my_words: Vec<String>,
    pub shortcuts: Vec<ShortcutRule>,
    pub builtin_shortcuts: bool,

    // Программы и полноэкранный режим
    pub work_in_fullscreen: bool,
    pub programs: Vec<ProgramRule>,

    // Интерфейс
    pub theme: String,    // "dark" | "light" | "system"
    pub language: String, // "system" | "ru" | "en"
    pub autostart: bool,
    pub eco_mode: bool,

    // Анимация исправления (оверлей — Шаг 3, превью уже работает)
    pub anim_type: String, // "none" | "blink" | "arc" | "wave" | "glow" | "sparks"
    pub anim_color: String,
    pub anim_hue: u16,
    pub anim_saturation: u8,
    pub anim_shimmer: u8,
    pub anim_speed: u8,
    pub anim_size: u8,
    pub anim_brightness: u8,

    // Звуки (глобальный движок — Шаг 3, превью уже работает)
    pub sound_keys_enabled: bool,
    pub sound_fix_enabled: bool,
    pub sound_volume: u8,
    pub sound_pitch: u8,
    pub sound_length: u8,
    pub sound_liveliness: u8,
    pub sound_deep_space_enter: bool,
    pub sound_preset: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            paused: false,
            mode: "balance".into(),
            fix_typos: true,
            fix_layout: true,
            fix_spaces: true,
            cursor_hints: false,
            hint_key: "Tab".into(),
            hint_delay_ms: 180,
            hint_min_len: 3,

            rule_names_cities: true,
            rule_sentence_start: true,
            rule_double_caps: true,
            rule_commas: true,
            rule_endings: false,
            rule_yo: true,
            rule_repeat_word: true,

            double_shift_undo: true,

            my_words: vec!["RemKeys".into()],
            shortcuts: vec![ShortcutRule {
                trigger: "кд".into(),
                expansion: "как дела".into(),
            }],
            builtin_shortcuts: true,

            work_in_fullscreen: false,
            programs: vec![
                ProgramRule {
                    id: "telegram".into(),
                    label: "Telegram".into(),
                    exe: "telegram.exe".into(),
                    subtitle: "Обычная программа".into(),
                    enabled: true,
                },
                ProgramRule {
                    id: "chrome".into(),
                    label: "Chrome".into(),
                    exe: "chrome.exe".into(),
                    subtitle: "Обычная программа".into(),
                    enabled: true,
                },
                ProgramRule {
                    id: "notepad".into(),
                    label: "Notepad".into(),
                    exe: "notepad.exe".into(),
                    subtitle: "Обычная программа".into(),
                    enabled: true,
                },
                ProgramRule {
                    id: "discord".into(),
                    label: "Discord".into(),
                    exe: "discord.exe".into(),
                    subtitle: "Обычная программа".into(),
                    enabled: true,
                },
                ProgramRule {
                    id: "code".into(),
                    label: "Code".into(),
                    exe: "code.exe".into(),
                    subtitle: "Редактор кода или терминал: выключено, чтобы не портить код".into(),
                    enabled: false,
                },
                ProgramRule {
                    id: "keepass".into(),
                    label: "KeePass".into(),
                    exe: "keepass.exe".into(),
                    subtitle: "Менеджер паролей: выключено ради безопасности".into(),
                    enabled: false,
                },
            ],

            theme: "dark".into(),
            language: "ru".into(),
            autostart: false,
            eco_mode: false,

            anim_type: "glow".into(),
            anim_color: "#f5f5f7".into(),
            anim_hue: 210,
            anim_saturation: 12,
            anim_shimmer: 30,
            anim_speed: 65,
            anim_size: 55,
            anim_brightness: 80,

            sound_keys_enabled: false,
            sound_fix_enabled: true,
            sound_volume: 60,
            sound_pitch: 50,
            sound_length: 45,
            sound_liveliness: 40,
            sound_deep_space_enter: true,
            sound_preset: "juicy".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppStats {
    pub total_fixes: u64,
    pub saved_keystrokes: u64,
    pub undone_fixes: u64,
    pub daily_fixes: HashMap<String, u64>,
}

impl AppStats {
    pub fn record_fix(&mut self, saved_chars: u64) {
        self.total_fixes += 1;
        self.saved_keystrokes += saved_chars;
        let key = today_key();
        *self.daily_fixes.entry(key).or_insert(0) += 1;
    }

    pub fn record_undo(&mut self) {
        self.undone_fixes += 1;
    }

    pub fn last_7_days(&self) -> Vec<(String, u64)> {
        let now_days = unix_days();
        (0..7)
            .rev()
            .map(|offset| {
                let d = now_days - offset;
                let (y, m, day) = civil_from_days(d);
                let key = format!("{y:04}-{m:02}-{day:02}");
                let short = format!("{day:02}.{m:02}");
                let count = self.daily_fixes.get(&key).copied().unwrap_or(0);
                (short, count)
            })
            .collect()
    }
}

pub fn config_path(base_dir: &Path) -> PathBuf {
    base_dir.join("config.json")
}

pub fn stats_path(base_dir: &Path) -> PathBuf {
    base_dir.join("stats.json")
}

pub fn load_config(base_dir: &Path) -> AppConfig {
    let path = config_path(base_dir);
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(base_dir: &Path, cfg: &AppConfig) {
    let _ = fs::create_dir_all(base_dir);
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(config_path(base_dir), json);
    }
}

pub fn load_stats(base_dir: &Path) -> AppStats {
    let path = stats_path(base_dir);
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_stats(base_dir: &Path, stats: &AppStats) {
    let _ = fs::create_dir_all(base_dir);
    if let Ok(json) = serde_json::to_string_pretty(stats) {
        let _ = fs::write(stats_path(base_dir), json);
    }
}

fn unix_days() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0)
}

pub fn today_key() -> String {
    let (y, m, d) = civil_from_days(unix_days());
    format!("{y:04}-{m:02}-{d:02}")
}

// Howard Hinnant's algorithm: days since 1970-01-01 -> (year, month, day)
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}
