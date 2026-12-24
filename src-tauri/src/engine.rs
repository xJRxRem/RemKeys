use crate::config::AppConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutLang {
    En,
    Ru,
}

#[derive(Debug, Clone)]
pub struct Correction {
    pub backspaces: usize,
    pub replacement: String,
    pub restore_text: String,
    pub switch_layout: Option<LayoutLang>,
    pub saved_keystrokes: u64,
}

#[derive(Debug, Clone)]
struct UndoState {
    backspaces_to_undo: usize,
    restore_text: String,
    restore_layout: Option<LayoutLang>,
}

pub struct TextEngine {
    typed_keys: Vec<(u32, bool, bool)>, // (vk, shifted, caps)
    prev_word: Option<String>,
    prev_word_ended_punct: bool,
    sentence_start: bool,
    last_undo: Option<UndoState>,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self {
            typed_keys: Vec::new(),
            prev_word: None,
            prev_word_ended_punct: false,
            sentence_start: false,
            last_undo: None,
        }
    }
}

impl TextEngine {
    pub fn reset_word(&mut self) {
        self.typed_keys.clear();
    }

    pub fn reset_context(&mut self) {
        self.typed_keys.clear();
        self.prev_word = None;
        self.prev_word_ended_punct = false;
        self.sentence_start = false;
    }

    pub fn pop_key(&mut self) {
        self.typed_keys.pop();
    }

    pub fn push_key(&mut self, vk: u32, shifted: bool, caps: bool, lang: LayoutLang) -> Option<char> {
        let ch = char_for_vk(vk, shifted, caps, lang)?;
        if self.typed_keys.len() < 80 {
            self.typed_keys.push((vk, shifted, caps));
        }
        Some(ch)
    }

    pub fn take_undo(&mut self) -> Option<(usize, String, Option<LayoutLang>)> {
        self.last_undo
            .take()
            .map(|u| (u.backspaces_to_undo, u.restore_text, u.restore_layout))
    }

    pub fn on_space(&mut self, active_lang: LayoutLang, cfg: &AppConfig) -> Option<Correction> {
        if self.typed_keys.is_empty() {
            self.prev_word = None;
            self.prev_word_ended_punct = false;
            return None;
        }

        let keys = std::mem::take(&mut self.typed_keys);
        let raw_word: String = keys
            .iter()
            .filter_map(|&(vk, sh, cap)| char_for_vk(vk, sh, cap, active_lang))
            .collect();
        let alt_lang = match active_lang {
            LayoutLang::En => LayoutLang::Ru,
            LayoutLang::Ru => LayoutLang::En,
        };
        let alt_word: String = keys
            .iter()
            .filter_map(|&(vk, sh, cap)| char_for_vk(vk, sh, cap, alt_lang))
            .collect();

        if raw_word.is_empty() {
            return None;
        }

        let (stem_raw, trail_punct) = split_trailing_punct(&raw_word);
        let ends_sentence = trail_punct.contains('.')
            || trail_punct.contains('!')
            || trail_punct.contains('?');

        let raw_lower = raw_word.to_lowercase();
        let stem_lower = stem_raw.to_lowercase();

        // 1. Пользовательские исключения ("Мои слова")
        if let Some(exact) = cfg.my_words.iter().find(|w| w.to_lowercase() == stem_lower) {
            let desired = format!("{exact}{trail_punct}");
            let corr = if desired != raw_word {
                let backspaces = raw_word.chars().count() + 1;
                let repl = format!("{desired} ");
                let orig = format!("{raw_word} ");
                self.last_undo = Some(UndoState {
                    backspaces_to_undo: repl.chars().count(),
                    restore_text: orig.clone(),
                    restore_layout: None,
                });
                Some(Correction {
                    backspaces,
                    replacement: repl,
                    restore_text: orig,
                    switch_layout: None,
                    saved_keystrokes: 2,
                })
            } else {
                None
            };
            self.advance_context(desired, ends_sentence, !trail_punct.is_empty());
            return corr;
        }

        // 2. Слово дважды ("в в магазин" -> "в магазин")
        if cfg.rule_repeat_word
            && !self.prev_word_ended_punct
            && !raw_word.is_empty()
            && trail_punct.is_empty()
        {
            if let Some(prev) = &self.prev_word {
                if prev.to_lowercase() == raw_lower
                    && raw_word.chars().all(|c| c.is_alphabetic())
                    && !matches!(raw_lower.as_str(), "ха" | "хи" | "хе" | "да" | "ну" | "а" | "о")
                {
                    let backspaces = raw_word.chars().count() + 1;
                    let orig = format!("{raw_word} ");
                    self.last_undo = Some(UndoState {
                        backspaces_to_undo: 0,
                        restore_text: orig.clone(),
                        restore_layout: None,
                    });
                    self.sentence_start = false;
                    return Some(Correction {
                        backspaces,
                        replacement: String::new(),
                        restore_text: orig,
                        switch_layout: None,
                        saved_keystrokes: backspaces as u64,
                    });
                }
            }
        }

        // 3. Пользовательские сокращения
        for rule in &cfg.shortcuts {
            if !rule.trigger.is_empty() && rule.trigger.to_lowercase() == stem_lower {
                let expanded = apply_case_hint(&stem_raw, &rule.expansion);
                let final_word = if self.sentence_start {
                    capitalize_first(&expanded)
                } else {
                    expanded
                };
                let full_repl = format!("{final_word}{trail_punct} ");
                let orig = format!("{raw_word} ");
                let backspaces = orig.chars().count();
                let saved = full_repl.chars().count().saturating_sub(backspaces) as u64 + 1;
                self.last_undo = Some(UndoState {
                    backspaces_to_undo: full_repl.chars().count(),
                    restore_text: orig.clone(),
                    restore_layout: None,
                });
                self.advance_context(final_word, ends_sentence, !trail_punct.is_empty());
                return Some(Correction {
                    backspaces,
                    replacement: full_repl,
                    restore_text: orig,
                    switch_layout: None,
                    saved_keystrokes: saved,
                });
            }
        }

        // 4. Встроенные сокращения ("Готовые сокращения")
        if cfg.builtin_shortcuts {
            if let Some(expansion) = lookup_builtin_shortcut(&stem_lower) {
                let expanded = apply_case_hint(&stem_raw, expansion);
                let final_word = if self.sentence_start {
                    capitalize_first(&expanded)
                } else {
                    expanded
                };
                let full_repl = format!("{final_word}{trail_punct} ");
                let orig = format!("{raw_word} ");
                let backspaces = orig.chars().count();
                let saved = full_repl.chars().count().saturating_sub(backspaces) as u64 + 1;
                self.last_undo = Some(UndoState {
                    backspaces_to_undo: full_repl.chars().count(),
                    restore_text: orig.clone(),
                    restore_layout: None,
                });
                self.advance_context(final_word, ends_sentence, !trail_punct.is_empty());
                return Some(Correction {
                    backspaces,
                    replacement: full_repl,
                    restore_text: orig,
                    switch_layout: None,
                    saved_keystrokes: saved,
                });
            }
        }

        // 5. Автопереключение раскладки
        let mut target_word = raw_word.clone();
        let mut switch_layout: Option<LayoutLang> = None;
        let mut used_stem = stem_raw.to_string();
        let mut used_punct = trail_punct.to_string();

        if cfg.fix_layout && !looks_like_url_or_code(&raw_word) {
            let should_switch = should_convert_layout(&raw_word, &alt_word, active_lang, &cfg.mode);
            if should_switch {
                target_word = alt_word;
                switch_layout = Some(alt_lang);
                let (s, p) = split_trailing_punct(&target_word);
                used_stem = s.to_string();
                used_punct = p.to_string();
            } else if !trail_punct.is_empty() && stem_raw.chars().count() >= 2 {
                let (alt_stem, _) = split_trailing_punct(&alt_word);
                if should_convert_layout(stem_raw, alt_stem, active_lang, &cfg.mode) {
                    target_word = format!("{alt_stem}{trail_punct}");
                    used_stem = alt_stem.to_string();
                    used_punct = trail_punct.to_string();
                    switch_layout = Some(alt_lang);
                }
            }
        }

        // 6. Две заглавные ("ПРивет" -> "Привет")
        if cfg.rule_double_caps && used_stem.chars().count() >= 3 {
            used_stem = fix_double_caps(&used_stem);
        }

        // 7. Буква ё
        if cfg.rule_yo {
            let lower = used_stem.to_lowercase();
            if let Some(with_yo) = lookup_yo(&lower) {
                used_stem = apply_case_hint(&used_stem, with_yo);
            }
        }

        // 8. Имена и города
        if cfg.rule_names_cities {
            let lower = used_stem.to_lowercase();
            if is_name_or_city(&lower) {
                used_stem = capitalize_first(&used_stem);
            }
        }

        // 9. Начало предложения
        if cfg.rule_sentence_start && self.sentence_start {
            used_stem = capitalize_first(&used_stem);
        }

        let candidate = format!("{used_stem}{used_punct}");

        // 10. Базовые запятые перед "но", "а", "что", "чтобы", "если", "который..."
        let mut insert_comma_before = false;
        if cfg.rule_commas && !self.prev_word_ended_punct {
            if let Some(prev) = &self.prev_word {
                let prev_l = prev.to_lowercase();
                let curr_l = used_stem.to_lowercase();
                let is_conj = matches!(
                    curr_l.as_str(),
                    "но" | "а" | "что" | "чтобы" | "если" | "который" | "которая" | "которое" | "которые"
                );
                let prev_is_guard = matches!(
                    prev_l.as_str(),
                    "и" | "или" | "да" | "ни" | "а" | "но" | "не" | "же" | "ли" | "бы"
                        | "потому" | "так" | "того" | "тем" | "в" | "на" | "с" | "к"
                        | "о" | "у" | "за" | "из" | "от" | "по" | "до"
                );
                if is_conj && !prev_is_guard && prev.chars().all(|c| c.is_alphabetic()) {
                    insert_comma_before = true;
                }
            }
        }

        let new_ends_sentence = used_punct.contains('.')
            || used_punct.contains('!')
            || used_punct.contains('?');
        let new_has_punct = !used_punct.is_empty();

        self.advance_context(used_stem.clone(), new_ends_sentence, new_has_punct);

        if candidate != raw_word || insert_comma_before || switch_layout.is_some() {
            if insert_comma_before {
                let orig = format!(" {raw_word} ");
                let repl = format!(", {candidate} ");
                let backspaces = orig.chars().count();
                let saved = if switch_layout.is_some() {
                    raw_word.chars().count() as u64 * 2 + 2
                } else {
                    2
                };
                self.last_undo = Some(UndoState {
                    backspaces_to_undo: repl.chars().count(),
                    restore_text: orig.clone(),
                    restore_layout: switch_layout.map(|_| active_lang),
                });
                return Some(Correction {
                    backspaces,
                    replacement: repl,
                    restore_text: orig,
                    switch_layout,
                    saved_keystrokes: saved,
                });
            }

            if candidate != raw_word {
                let orig = format!("{raw_word} ");
                let repl = format!("{candidate} ");
                let backspaces = orig.chars().count();
                let saved = if switch_layout.is_some() {
                    raw_word.chars().count() as u64 * 2
                } else {
                    2
                };
                self.last_undo = Some(UndoState {
                    backspaces_to_undo: repl.chars().count(),
                    restore_text: orig.clone(),
                    restore_layout: switch_layout.map(|_| active_lang),
                });
                return Some(Correction {
                    backspaces,
                    replacement: repl,
                    restore_text: orig,
                    switch_layout,
                    saved_keystrokes: saved,
                });
            }
        }

        let _ = target_word;
        None
    }

    fn advance_context(&mut self, word: String, ends_sentence: bool, ended_punct: bool) {
        self.prev_word = Some(word);
        self.prev_word_ended_punct = ended_punct;
        self.sentence_start = ends_sentence;
    }
}

pub fn char_for_vk(vk: u32, shifted: bool, caps: bool, lang: LayoutLang) -> Option<char> {
    let upper = shifted ^ caps;
    let ch = match lang {
        LayoutLang::En => match vk {
            0x41..=0x5A => {
                let base = (b'a' + (vk as u8 - 0x41)) as char;
                if upper { base.to_ascii_uppercase() } else { base }
            }
            0x30..=0x39 => {
                let idx = (vk - 0x30) as usize;
                const NUM: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
                const SH: [char; 10] = [')', '!', '@', '#', '$', '%', '^', '&', '*', '('];
                if shifted { SH[idx] } else { NUM[idx] }
            }
            0xBA => if shifted { ':' } else { ';' }, // VK_OEM_1
            0xBB => if shifted { '+' } else { '=' }, // VK_OEM_PLUS
            0xBC => if shifted { '<' } else { ',' }, // VK_OEM_COMMA
            0xBD => if shifted { '_' } else { '-' }, // VK_OEM_MINUS
            0xBE => if shifted { '>' } else { '.' }, // VK_OEM_PERIOD
            0xBF => if shifted { '?' } else { '/' }, // VK_OEM_2
            0xC0 => if shifted { '~' } else { '`' }, // VK_OEM_3
            0xDB => if shifted { '{' } else { '[' }, // VK_OEM_4
            0xDD => if shifted { '}' } else { ']' }, // VK_OEM_6
            0xDE => if shifted { '"' } else { '\'' }, // VK_OEM_7
            _ => return None,
        },
        LayoutLang::Ru => match vk {
            0x41 => if upper { 'Ф' } else { 'ф' },
            0x42 => if upper { 'И' } else { 'и' },
            0x43 => if upper { 'С' } else { 'с' },
            0x44 => if upper { 'В' } else { 'в' },
            0x45 => if upper { 'У' } else { 'у' },
            0x46 => if upper { 'А' } else { 'а' },
            0x47 => if upper { 'П' } else { 'п' },
            0x48 => if upper { 'Р' } else { 'р' },
            0x49 => if upper { 'Ш' } else { 'ш' },
            0x4A => if upper { 'О' } else { 'о' },
            0x4B => if upper { 'Л' } else { 'л' },
            0x4C => if upper { 'Д' } else { 'д' },
            0x4D => if upper { 'Ь' } else { 'ь' },
            0x4E => if upper { 'Т' } else { 'т' },
            0x4F => if upper { 'Щ' } else { 'щ' },
            0x50 => if upper { 'З' } else { 'з' },
            0x51 => if upper { 'Й' } else { 'й' },
            0x52 => if upper { 'К' } else { 'к' },
            0x53 => if upper { 'Ы' } else { 'ы' },
            0x54 => if upper { 'Е' } else { 'е' },
            0x55 => if upper { 'Г' } else { 'г' },
            0x56 => if upper { 'М' } else { 'м' },
            0x57 => if upper { 'Ц' } else { 'ц' },
            0x58 => if upper { 'Ч' } else { 'ч' },
            0x59 => if upper { 'Н' } else { 'н' },
            0x5A => if upper { 'Я' } else { 'я' },
            0xBA => if upper { 'Ж' } else { 'ж' },
            0xBC => if upper { 'Б' } else { 'б' },
            0xBE => if upper { 'Ю' } else { 'ю' },
            0xC0 => if upper { 'Ё' } else { 'ё' },
            0xDB => if upper { 'Х' } else { 'х' },
            0xDD => if upper { 'Ъ' } else { 'ъ' },
            0xDE => if upper { 'Э' } else { 'э' },
            0xBF => if shifted { ',' } else { '.' },
            0xBD => if shifted { '_' } else { '-' },
            0xBB => if shifted { '+' } else { '=' },
            0x30..=0x39 => {
                let idx = (vk - 0x30) as usize;
                const NUM: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
                const SH: [char; 10] = [')', '!', '"', '№', ';', '%', ':', '?', '*', '('];
                if shifted { SH[idx] } else { NUM[idx] }
            }
            _ => return None,
        },
    };
    Some(ch)
}

fn split_trailing_punct(s: &str) -> (&str, &str) {
    let trimmed = s.trim_end_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':'));
    let split = trimmed.len();
    (&s[..split], &s[split..])
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn apply_case_hint(source: &str, target: &str) -> String {
    let mut chars = source.chars();
    if let Some(first) = chars.next() {
        if first.is_uppercase() {
            return capitalize_first(target);
        }
    }
    target.to_string()
}

fn fix_double_caps(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() >= 3
        && chars[0].is_uppercase()
        && chars[1].is_uppercase()
        && chars[2].is_lowercase()
        && chars[2..].iter().all(|c| c.is_lowercase() || !c.is_alphabetic())
    {
        let mut out = String::with_capacity(word.len());
        out.push(chars[0]);
        for c in &chars[1..] {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        }
        out
    } else {
        word.to_string()
    }
}

fn looks_like_url_or_code(word: &str) -> bool {
    let l = word.to_lowercase();
    if l.contains("://")
        || l.contains('@')
        || l.contains('_')
        || l.contains('/')
        || l.starts_with("www.")
        || l.ends_with(".com")
        || l.ends_with(".ru")
        || l.ends_with(".org")
        || l.ends_with(".net")
        || l.ends_with(".io")
        || l.ends_with(".exe")
        || l.ends_with(".json")
        || l.ends_with(".rs")
        || l.ends_with(".js")
        || l.ends_with(".html")
        || l.ends_with(".css")
        || l.ends_with(".py")
        || l.ends_with(".png")
        || l.ends_with(".mp4")
    {
        return true;
    }
    word.chars().any(|c| c.is_ascii_digit())
}

fn has_en_vowel(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u' | 'y'))
}

fn has_ru_vowel(s: &str) -> bool {
    s.to_lowercase()
        .chars()
        .any(|c| matches!(c, 'а' | 'е' | 'ё' | 'и' | 'о' | 'у' | 'ы' | 'э' | 'ю' | 'я'))
}

fn should_convert_layout(raw: &str, alt: &str, active: LayoutLang, mode: &str) -> bool {
    let raw_l = raw.to_lowercase();
    let alt_l = alt.to_lowercase();
    let len = raw.chars().count();
    if len < 2 {
        return false;
    }

    match active {
        LayoutLang::En => {
            if is_known_english(&raw_l) {
                return false;
            }
            if is_known_mistyped_ru(&raw_l) {
                return true;
            }
            if mode == "careful" {
                return false;
            }
            // Внутренние знаки препинания (б, ю, ж, э, х, ъ, ё) превращают слово в чистую кириллицу
            if alt_l.chars().all(|c| ('а'..='я').contains(&c) || c == 'ё')
                && raw_l.chars().any(|c| matches!(c, ',' | '.' | ';' | '\'' | '[' | ']' | '`'))
                && has_ru_vowel(&alt_l)
                && len >= 3
            {
                return true;
            }
            // Нет английских гласных, но в русской раскладке есть гласные
            if len >= 3
                && raw_l.chars().all(|c| c.is_ascii_alphabetic())
                && !has_en_vowel(&raw_l)
                && has_ru_vowel(&alt_l)
            {
                return true;
            }
            if mode == "bold" && len >= 2 && matches!(raw_l.as_str(), "lf" | "lj" | "yf" | "pf" | "bp" | "jn" | "nt" | "nj" | "gj" | "cj") {
                return true;
            }
            false
        }
        LayoutLang::Ru => {
            if is_known_russian(&raw_l) {
                return false;
            }
            if is_known_english(&alt_l) && alt_l.len() >= 2 {
                // В режиме "careful" только длинные явные английские слова
                return if mode == "careful" { alt_l.len() >= 4 } else { true };
            }
            false
        }
    }
}

fn is_known_mistyped_ru(s: &str) -> bool {
    matches!(
        s,
        "ghbdtn" | "ghbdt" | "rfr" | "ltkf" | "rfrbt" | "xnj" | "xnj,s" | "dct" | "dctulf"
            | "vjue" | "vj;tn" | "vj;yj" | "ye;yj" | "njkmrj" | "tckb" | "rjulf" | "gjxtve"
            | "gjnjve" | "gjrf" | "cgfcb,j" | "gj;fkeqcnf" | "ctujlyz" | "pfdnhf" | "dtxth"
            | "enhj" | "lj,hsq" | "ctqxfc" | "jxtym" | "ghjcnj" | "ybxtuj" | "bpdbyb"
            | "crjkmrj" | "ytvyjuj" | "hf,jnftn" | "ghj,ktvf" | "gbitn" | "djn" | "bkb"
            | "ntktajy" | "lheu" | "xbnfnm" | "gbcfnm" | "kexibq" | "gjbcr" | "nfr" | "lfq"
            | "jlyf" | "jlyj" | "jyb" | "jyf" | "tuj" | "tcnm" | "yjvth" | "f,cjk.nyj"
            | "gjxnb" | "cjdctv" | "njxysq" | "rjkjyrf" | "rjvgm.nth" | "rkfdbinf" | "rkfdbinfz"
            | "dshf;tybt" | "xnjnj" | "rfrnj" | "ujhjl" | "dhtvz" | "lhjps" | "yjxm" | "ltym"
            | "ghfdbkmyj" | "ytghfdbkmyj" | "pyf." | "levf." | "levftim" | "ecgt." | "pfcenm"
            | "pf,sk" | "djpvj;yj" | "yflj" | "cegth" | "rheujv" | "rhenj" | "rfqa" | "yfqc"
    )
}

fn is_known_english(s: &str) -> bool {
    matches!(
        s,
        "hi" | "yo" | "ok" | "no" | "yes" | "go" | "gg" | "wp" | "gl" | "hf" | "id" | "pc" | "ui"
            | "ux" | "ai" | "os" | "ru" | "en" | "tv" | "dj" | "hp" | "xp" | "kd" | "dm" | "pm"
            | "vk" | "tg" | "tt" | "yt" | "vs" | "db" | "js" | "rs" | "py" | "ts" | "ip" | "gb"
            | "mb" | "kb" | "tb" | "hr" | "pr" | "qa" | "to" | "do" | "so" | "in" | "on" | "up"
            | "at" | "by" | "my" | "me" | "he" | "we" | "us" | "if" | "is" | "it" | "as" | "or"
            | "am" | "an" | "of" | "be" | "hello" | "world" | "help" | "please" | "thanks"
            | "thank" | "sorry" | "code" | "git" | "github" | "gui" | "test" | "chat" | "game"
            | "games" | "discord" | "steam" | "chrome" | "telegram" | "youtube" | "google"
            | "windows" | "admin" | "login" | "password" | "index" | "start" | "stop" | "search"
            | "update" | "download" | "upload" | "input" | "output" | "rust" | "tauri" | "config"
            | "desktop" | "smart" | "kill" | "loot" | "push" | "rush" | "safe" | "raid" | "fps"
            | "ping" | "mods" | "mod" | "boss" | "drop" | "map" | "check" | "clean" | "log"
            | "bug" | "fix" | "rus" | "eng" | "play" | "team" | "win" | "lose" | "bro" | "pls"
            | "thx" | "btw" | "tbh" | "idk" | "imo" | "nvm" | "afk" | "brb" | "lol" | "omg"
            | "wtf" | "vip" | "pro" | "noob" | "bot" | "top" | "ban" | "kick" | "lag" | "aim"
            | "dps" | "lvl" | "max" | "min" | "buy" | "eco" | "mid" | "run" | "dev" | "app"
            | "api" | "rem" | "remkeys" | "keys" | "ctrl" | "alt" | "shift" | "tab" | "enter"
            | "esc" | "space" | "file" | "open" | "save" | "edit" | "view" | "copy" | "paste"
            | "name" | "time" | "date" | "user" | "home" | "page" | "link" | "site" | "info"
            | "news" | "dark" | "light" | "auto" | "true" | "false" | "null" | "void" | "let"
            | "mut" | "pub" | "use" | "for" | "the" | "and" | "but" | "not" | "you" | "all"
            | "can" | "had" | "her" | "was" | "one" | "our" | "out" | "day" | "get" | "has"
            | "him" | "his" | "how" | "man" | "new" | "now" | "old" | "see" | "two" | "way"
            | "who" | "did" | "its" | "put" | "say" | "she" | "too" | "wtf" | "vpn" | "dns"
            | "cpu" | "gpu" | "ram" | "ssd" | "hdd" | "usb" | "exe" | "zip" | "pdf" | "png"
            | "jpg" | "mp3" | "mp4" | "wav" | "flac" | "txt" | "csv" | "xml" | "svg"
    )
}

fn is_known_russian(s: &str) -> bool {
    matches!(
        s,
        "да" | "нет" | "он" | "она" | "они" | "оно" | "мы" | "вы" | "ты" | "как" | "что" | "где"
            | "кто" | "там" | "тут" | "все" | "всё" | "вот" | "еще" | "ещё" | "для" | "или"
            | "под" | "над" | "при" | "без" | "про" | "так" | "уже" | "два" | "три" | "дом"
            | "мир" | "сон" | "лес" | "год" | "раз" | "час" | "день" | "ночь" | "если" | "хотя"
            | "тоже" | "было" | "есть" | "надо" | "будет" | "может" | "очень" | "просто"
            | "только" | "когда" | "чтобы" | "потом" | "сейчас" | "привет" | "пока" | "спасибо"
            | "норм" | "ладно" | "ладн" | "круто" | "кайф" | "найс" | "чел" | "бро" | "го"
            | "ок" | "ну" | "не" | "ни" | "но" | "же" | "ли" | "бы" | "то" | "до" | "от" | "из"
            | "за" | "на" | "по" | "со" | "ко" | "во"
    )
}

fn lookup_builtin_shortcut(s: &str) -> Option<&'static str> {
    match s {
        "спс" => Some("спасибо"),
        "пж" | "пжл" | "плз" => Some("пожалуйста"),
        "мб" => Some("может быть"),
        "оч" => Some("очень"),
        "кст" => Some("кстати"),
        "ща" | "щас" => Some("сейчас"),
        "норм" => Some("нормально"),
        "тк" => Some("так как"),
        "тд" => Some("так далее"),
        "тп" => Some("тому подобное"),
        "др" => Some("день рождения"),
        "крч" => Some("короче"),
        "вобще" => Some("вообще"),
        "скок" => Some("сколько"),
        "тож" => Some("тоже"),
        "ток" => Some("только"),
        "поч" => Some("почему"),
        "зач" => Some("зачем"),
        "ладн" => Some("ладно"),
        "прив" => Some("привет"),
        "дд" => Some("добрый день"),
        "дв" => Some("добрый вечер"),
        "ду" => Some("доброе утро"),
        "спкн" => Some("спокойной ночи"),
        "нр" => Some("например"),
        "см" => Some("смотри"),
        "обяз" => Some("обязательно"),
        "тел" => Some("телефон"),
        "сек" => Some("секунду"),
        "мин" => Some("минуту"),
        "инфо" => Some("информация"),
        "всмысле" => Some("в смысле"),
        _ => None,
    }
}

fn lookup_yo(s: &str) -> Option<&'static str> {
    match s {
        "еще" => Some("ещё"),
        "зеленый" => Some("зелёный"),
        "черный" => Some("чёрный"),
        "желтый" => Some("жёлтый"),
        "теплый" => Some("тёплый"),
        "легкий" => Some("лёгкий"),
        "твердый" => Some("твёрдый"),
        "темный" => Some("тёмный"),
        "тяжелый" => Some("тяжёлый"),
        "дешевый" => Some("дешёвый"),
        "прием" => Some("приём"),
        "объем" => Some("объём"),
        "подъем" => Some("подъём"),
        "съем" => Some("съём"),
        "съемка" => Some("съёмка"),
        "идет" => Some("идёт"),
        "ждет" => Some("ждёт"),
        "поет" => Some("поёт"),
        "дает" => Some("даёт"),
        "встает" => Some("встаёт"),
        "пьет" => Some("пьёт"),
        "бьет" => Some("бьёт"),
        "льет" => Some("льёт"),
        "шьет" => Some("шьёт"),
        "живет" => Some("живёт"),
        "берет" => Some("берёт"),
        "ведет" => Some("ведёт"),
        "зовет" => Some("зовёт"),
        "несет" => Some("несёт"),
        "везет" => Some("везёт"),
        "течет" => Some("течёт"),
        "печет" => Some("печёт"),
        "ребенок" => Some("ребёнок"),
        "котенок" => Some("котёнок"),
        "елка" => Some("ёлка"),
        "еж" => Some("ёж"),
        "мед" => Some("мёд"),
        "лед" => Some("лёд"),
        "пес" => Some("пёс"),
        "счет" => Some("счёт"),
        "расчет" => Some("расчёт"),
        "отчет" => Some("отчёт"),
        "почет" => Some("почёт"),
        "полет" => Some("полёт"),
        "перелет" => Some("перелёт"),
        "самолет" => Some("самолёт"),
        "вертолет" => Some("вертолёт"),
        "пришел" => Some("пришёл"),
        "ушел" => Some("ушёл"),
        "пошел" => Some("пошёл"),
        "нашел" => Some("нашёл"),
        "зашел" => Some("зашёл"),
        "вдвоем" => Some("вдвоём"),
        "втроем" => Some("втроём"),
        "свое" => Some("своё"),
        "мое" => Some("моё"),
        "твое" => Some("твоё"),
        "ее" => Some("её"),
        "серьезный" => Some("серьёзный"),
        "серьезно" => Some("серьёзно"),
        "надежный" => Some("надёжный"),
        "актер" => Some("актёр"),
        "шофер" => Some("шофёр"),
        "костер" => Some("костёр"),
        "ковер" => Some("ковёр"),
        "орел" => Some("орёл"),
        "осел" => Some("осёл"),
        "козел" => Some("козёл"),
        "перекресток" => Some("перекрёсток"),
        "вперед" => Some("вперёд"),
        "учеба" => Some("учёба"),
        "ученый" => Some("учёный"),
        "прическа" => Some("причёска"),
        "прическу" => Some("причёску"),
        "щека" => Some("щёка"),
        "щетка" => Some("щётка"),
        "звезды" => Some("звёзды"),
        "слезы" => Some("слёзы"),
        "колеса" => Some("колёса"),
        "ведра" => Some("вёдра"),
        "зерна" => Some("зёрна"),
        "озера" => Some("озёра"),
        "бревна" => Some("брёвна"),
        _ => None,
    }
}

fn is_name_or_city(s: &str) -> bool {
    matches!(
        s,
        "саша" | "маша" | "даша" | "паша" | "вася" | "петя" | "коля" | "дима" | "ваня" | "аня"
            | "катя" | "лена" | "оля" | "юля" | "алексей" | "максим" | "никита" | "артем"
            | "артём" | "игорь" | "иван" | "сергей" | "михаил" | "дмитрий" | "россия"
            | "москва" | "москве" | "москву" | "питер" | "петербург" | "новосибирск"
            | "екатеринбург" | "казань" | "красноярск" | "самара" | "ростов" | "воронеж"
            | "краснодар" | "сочи" | "уфа" | "пермь" | "омск" | "томск" | "владивосток"
    )
}
