use crate::config::AppConfig;
use crate::dict::{fold_yo, Dict};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutLang {
    En,
    Ru,
}

#[derive(Debug, Clone)]
pub struct Correction {
    pub backspaces: usize,
    pub replacement: String,
    pub switch_layout: Option<LayoutLang>,
    pub saved_keystrokes: u64,
    pub kind: &'static str,
}

#[derive(Debug, Clone)]
struct UndoState {
    backspaces_to_undo: usize,
    restore_text: String,
    restore_layout: Option<LayoutLang>,
}

pub struct TextEngine {
    typed_keys: Vec<(u32, bool, bool)>,
    prev_words: Vec<String>,
    prev_word_ended_punct: bool,
    prev_trailing_comma_inserted: bool,
    sentence_start: bool,
    last_undo: Option<UndoState>,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self {
            typed_keys: Vec::new(),
            prev_words: Vec::new(),
            prev_word_ended_punct: false,
            prev_trailing_comma_inserted: false,
            sentence_start: false,
            last_undo: None,
        }
    }
}

impl TextEngine {
    pub fn reset_context(&mut self) {
        self.typed_keys.clear();
        self.prev_words.clear();
        self.prev_word_ended_punct = false;
        self.prev_trailing_comma_inserted = false;
        self.sentence_start = false;
    }

    pub fn pop_key(&mut self) {
        if self.typed_keys.pop().is_none() {
            self.prev_words.clear();
            self.prev_word_ended_punct = false;
            self.prev_trailing_comma_inserted = false;
            self.sentence_start = false;
        }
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

    pub fn on_space(&mut self, active_lang: LayoutLang, cfg: &AppConfig, dict: &Dict) -> Option<Correction> {
        if self.typed_keys.is_empty() {
            self.prev_words.clear();
            self.prev_word_ended_punct = false;
            self.prev_trailing_comma_inserted = false;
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
                self.make_word_corr(&raw_word, &desired, None, 2, "Мои слова")
            } else {
                None
            };
            self.push_context(desired, ends_sentence, !trail_punct.is_empty(), false);
            return corr;
        }

        // 2. Слово дважды ("в в магазин" -> "в магазин")
        if cfg.rule_repeat_word && !self.prev_word_ended_punct && trail_punct.is_empty() {
            if let Some(prev) = self.prev_words.last() {
                if prev.to_lowercase() == raw_lower
                    && raw_word.chars().all(|c| c.is_alphabetic())
                    && !matches!(raw_lower.as_str(), "ха" | "хи" | "хе" | "да" | "ну" | "а" | "о" | "бля")
                {
                    let backspaces = raw_word.chars().count() + 1;
                    self.last_undo = Some(UndoState {
                        backspaces_to_undo: 0,
                        restore_text: format!("{raw_word} "),
                        restore_layout: None,
                    });
                    self.sentence_start = false;
                    self.prev_trailing_comma_inserted = false;
                    return Some(Correction {
                        backspaces,
                        replacement: String::new(),
                        switch_layout: None,
                        saved_keystrokes: backspaces as u64,
                        kind: "Повтор",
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
                let desired = format!("{final_word}{trail_punct}");
                let corr = self.make_word_corr(&raw_word, &desired, None, 0, "Сокращение");
                self.push_context_multi(&final_word, ends_sentence, !trail_punct.is_empty(), false);
                return corr;
            }
        }

        let mut switch_layout: Option<LayoutLang> = None;
        let mut used_stem = stem_raw.to_string();
        let mut used_punct = trail_punct.to_string();
        let mut skip_dict_and_layout = false;
        let mut word_kind: &'static str = "Исправление";

        // 4. Готовые сокращения (однословные идут дальше в правила запятых: кст -> кстати, )
        if cfg.builtin_shortcuts {
            if let Some(expansion) = lookup_builtin_shortcut(&stem_lower) {
                let expanded = apply_case_hint(&stem_raw, expansion);
                if expansion.contains(' ') {
                    let final_word = if self.sentence_start {
                        capitalize_first(&expanded)
                    } else {
                        expanded
                    };
                    let desired = format!("{final_word}{trail_punct}");
                    let corr = self.make_word_corr(&raw_word, &desired, None, 0, "Сокращение");
                    self.push_context_multi(&final_word, ends_sentence, !trail_punct.is_empty(), false);
                    return corr;
                } else {
                    used_stem = expanded;
                    skip_dict_and_layout = true;
                    word_kind = "Сокращение";
                }
            }
        }

        // 5. Автопереключение раскладки (EN -> RU через 150k словарь, RU -> EN по компактному списку)
        if !skip_dict_and_layout && cfg.fix_layout && !looks_like_url_or_code(&raw_word) {
            if should_convert_layout(&raw_word, &alt_word, active_lang, &cfg.mode, dict) {
                switch_layout = Some(alt_lang);
                let (s, p) = split_trailing_punct(&alt_word);
                used_stem = s.to_string();
                used_punct = p.to_string();
                word_kind = "Раскладка";
            } else if !trail_punct.is_empty() && stem_raw.chars().count() >= 2 {
                let (alt_stem, _) = split_trailing_punct(&alt_word);
                if should_convert_layout(stem_raw, alt_stem, active_lang, &cfg.mode, dict) {
                    used_stem = alt_stem.to_string();
                    used_punct = trail_punct.to_string();
                    switch_layout = Some(alt_lang);
                    word_kind = "Раскладка";
                }
            }
        }

        // 6. Две заглавные ("ПРивет" -> "Привет")
        if !skip_dict_and_layout && cfg.rule_double_caps && used_stem.chars().count() >= 3 {
            let fixed = fix_double_caps(&used_stem);
            if fixed != used_stem {
                used_stem = fixed;
                if word_kind == "Исправление" {
                    word_kind = "Регистр";
                }
            }
        }

        // 7. Русские опечатки и разделение слипшихся слов
        let prev1_lower = self.prev_words.last().map(|s| s.to_lowercase());
        if !skip_dict_and_layout
            && is_cyrillic_only(&used_stem)
            && !is_all_caps_or_camel(&used_stem)
            && !is_protected_slang(&used_stem.to_lowercase())
        {
            let lower = used_stem.to_lowercase();
            let folded = fold_yo(&lower);
            let mut fixed_by_table = false;

            if cfg.fix_typos {
                if let Some(ctx_fix) = lookup_context_typo(prev1_lower.as_deref(), &folded) {
                    used_stem = apply_case_hint(&used_stem, ctx_fix);
                    fixed_by_table = true;
                    if switch_layout.is_none() {
                        word_kind = "Опечатка";
                    }
                } else if let Some(exact_fix) = lookup_exact_ru_typo(&folded) {
                    used_stem = apply_case_hint(&used_stem, exact_fix);
                    fixed_by_table = true;
                    if switch_layout.is_none() {
                        word_kind = "Опечатка";
                    }
                }
            }

            if !fixed_by_table && cfg.fix_spaces {
                if let Some(split_fix) = lookup_exact_ru_split(&folded) {
                    used_stem = apply_case_hint(&used_stem, split_fix);
                    fixed_by_table = true;
                    if switch_layout.is_none() {
                        word_kind = "Пробел";
                    }
                }
            }

            if !fixed_by_table && dict.info(&folded).is_none() {
                let elongated = has_triple_char(&folded);
                if !elongated || cfg.mode == "bold" {
                    let max_rank_d1 = match cfg.mode.as_str() {
                        "careful" => 40_000,
                        "bold" => 150_000,
                        _ => 100_000,
                    };
                    let mut done = false;

                    if cfg.fix_typos {
                        if let Some((cand, _, freq)) = dict.suggest(&folded, 1, max_rank_d1) {
                            if cfg.mode != "careful" || freq >= 400 {
                                used_stem = apply_case_hint(&used_stem, &cand);
                                done = true;
                                if switch_layout.is_none() {
                                    word_kind = "Опечатка";
                                }
                            }
                        }
                    }

                    if !done && cfg.fix_spaces && folded.chars().count() >= 6 {
                        let max_rank_seg = if cfg.mode == "careful" { 25_000 } else { 65_000 };
                        if let Some(seg) = dict.segment(&folded, max_rank_seg) {
                            used_stem = apply_case_hint(&used_stem, &seg);
                            done = true;
                            if switch_layout.is_none() {
                                word_kind = "Пробел";
                            }
                        }
                    }

                    if !done && cfg.fix_typos && cfg.mode != "careful" && folded.chars().count() >= 6 {
                        let max_rank_d2 = if cfg.mode == "bold" { 20_000 } else { 12_000 };
                        if let Some((cand, _, freq)) = dict.suggest(&folded, 2, max_rank_d2) {
                            if freq >= 1_500 {
                                used_stem = apply_case_hint(&used_stem, &cand);
                                if switch_layout.is_none() {
                                    word_kind = "Опечатка";
                                }
                            }
                        }
                    }
                }
            }
        }

        // 8. Базовое согласование окончаний (род после он/она)
        if cfg.rule_endings && !self.prev_word_ended_punct && !used_stem.contains(' ') {
            if let Some(p1) = prev1_lower.as_deref() {
                if let Some(fixed_end) = fix_past_gender(p1, &used_stem.to_lowercase()) {
                    used_stem = apply_case_hint(&used_stem, fixed_end);
                    if switch_layout.is_none() {
                        word_kind = "Окончание";
                    }
                }
            }
        }

        // 9. Буква ё
        if cfg.rule_yo && !used_stem.contains(' ') {
            let lower = used_stem.to_lowercase();
            if let Some(with_yo) = lookup_yo(&lower) {
                let updated = apply_case_hint(&used_stem, with_yo);
                if updated != used_stem {
                    used_stem = updated;
                    if word_kind == "Исправление" {
                        word_kind = "Буква ё";
                    }
                }
            }
        }

        // 10. Имена и города
        if cfg.rule_names_cities && !used_stem.contains(' ') {
            let lower = used_stem.to_lowercase();
            if is_name_or_city(&lower) {
                let updated = capitalize_first(&used_stem);
                if updated != used_stem {
                    used_stem = updated;
                    if word_kind == "Исправление" {
                        word_kind = "Имя/город";
                    }
                }
            }
        }

        // 11. Начало предложения
        if cfg.rule_sentence_start && self.sentence_start {
            let updated = capitalize_first(&used_stem);
            if updated != used_stem {
                used_stem = updated;
                if word_kind == "Исправление" {
                    word_kind = "Регистр";
                }
            }
        }

        let candidate = format!("{used_stem}{used_punct}");
        let curr_lower = used_stem.to_lowercase();
        let curr_has_punct = !used_punct.is_empty();
        let new_ends_sentence = used_punct.contains('.')
            || used_punct.contains('!')
            || used_punct.contains('?');

        // 12. Умные запятые
        if cfg.rule_commas {
            // 12.0. Разделённые слипшиеся союзы и вводные ("потомучто" -> ", потому что ", "вобщем" -> "в общем, ")
            if used_stem.contains(' ') {
                let parts: Vec<&str> = used_stem.split_whitespace().collect();
                if parts.len() == 2 {
                    let w0 = parts[0].to_lowercase();
                    let w1 = parts[1].to_lowercase();
                    if is_compound_conj(&w0, &w1)
                        && !self.prev_word_ended_punct
                        && prev1_lower.as_deref().map_or(false, |p| !is_comma_guard(p))
                    {
                        let orig = format!(" {raw_word} ");
                        let repl = format!(", {candidate} ");
                        let backspaces = orig.chars().count();
                        self.last_undo = Some(UndoState {
                            backspaces_to_undo: repl.chars().count(),
                            restore_text: orig,
                            restore_layout: switch_layout.map(|_| active_lang),
                        });
                        self.push_context_multi(&used_stem, new_ends_sentence, curr_has_punct, false);
                        return Some(Correction {
                            backspaces,
                            replacement: repl,
                            switch_layout,
                            saved_keystrokes: 3,
                            kind: "Запятая",
                        });
                    }
                    if is_two_word_intro(&w0, &w1) && !curr_has_punct {
                        let mid_sentence = !self.prev_words.is_empty() && !self.prev_word_ended_punct;
                        let wrap_left = mid_sentence
                            && prev1_lower.as_deref().map_or(false, |p| !is_comma_guard(p));
                        let (orig, repl) = if wrap_left {
                            (format!(" {raw_word} "), format!(", {candidate}, "))
                        } else {
                            (format!("{raw_word} "), format!("{candidate}, "))
                        };
                        let backspaces = orig.chars().count();
                        self.last_undo = Some(UndoState {
                            backspaces_to_undo: repl.chars().count(),
                            restore_text: orig,
                            restore_layout: switch_layout.map(|_| active_lang),
                        });
                        self.push_context_multi(&used_stem, new_ends_sentence, true, true);
                        return Some(Correction {
                            backspaces,
                            replacement: repl,
                            switch_layout,
                            saved_keystrokes: 3,
                            kind: "Запятая",
                        });
                    }
                }
            } else {
                let n_prev = self.prev_words.len();

                // 12а. Откат запятой в "конечно, же" -> "конечно же"
                if self.prev_trailing_comma_inserted
                    && prev1_lower.as_deref() == Some("конечно")
                    && curr_lower == "же"
                {
                    let orig = format!(", {raw_word} ");
                    let repl = format!(" {candidate} ");
                    let backspaces = orig.chars().count();
                    self.last_undo = Some(UndoState {
                        backspaces_to_undo: repl.chars().count(),
                        restore_text: orig,
                        restore_layout: switch_layout.map(|_| active_lang),
                    });
                    self.push_context(used_stem, new_ends_sentence, curr_has_punct, false);
                    return Some(Correction {
                        backspaces,
                        replacement: repl,
                        switch_layout,
                        saved_keystrokes: 1,
                        kind: "Запятая",
                    });
                }

                if !self.prev_word_ended_punct {
                    let p1 = n_prev.checked_sub(1).map(|i| self.prev_words[i].as_str());
                    let p2 = n_prev.checked_sub(2).map(|i| self.prev_words[i].as_str());
                    let p3 = n_prev.checked_sub(3).map(|i| self.prev_words[i].as_str());
                    let p1l = p1.map(|s| s.to_lowercase());
                    let p2l = p2.map(|s| s.to_lowercase());
                    let p3l = p3.map(|s| s.to_lowercase());

                    // 12б. Трёхсловные вводные: "на самом деле", "с другой стороны"...
                    if let (Some(w2), Some(w1), Some(l2), Some(l1)) =
                        (p2, p1, p2l.as_deref(), p1l.as_deref())
                    {
                        if is_three_word_intro(l2, l1, &curr_lower) && !curr_has_punct {
                            let before_ok = p3l.as_deref().map_or(false, |w| !is_comma_guard(w));
                            let (orig, repl) = if before_ok {
                                (
                                    format!(" {w2} {w1} {raw_word} "),
                                    format!(", {w2} {w1} {candidate}, "),
                                )
                            } else {
                                (
                                    format!("{w2} {w1} {raw_word} "),
                                    format!("{w2} {w1} {candidate}, "),
                                )
                            };
                            let backspaces = orig.chars().count();
                            self.last_undo = Some(UndoState {
                                backspaces_to_undo: repl.chars().count(),
                                restore_text: orig,
                                restore_layout: switch_layout.map(|_| active_lang),
                            });
                            self.push_context(used_stem, new_ends_sentence, true, true);
                            return Some(Correction {
                                backspaces,
                                replacement: repl,
                                switch_layout,
                                saved_keystrokes: 2,
                                kind: "Запятая",
                            });
                        }

                        // Трёхсловные составные союзы: "для того чтобы", "из-за того что"...
                        if is_three_word_conj(l2, l1, &curr_lower)
                            && p3l.as_deref().map_or(false, |w| !is_comma_guard(w))
                        {
                            let orig = format!(" {w2} {w1} {raw_word} ");
                            let repl = format!(", {w2} {w1} {candidate} ");
                            let backspaces = orig.chars().count();
                            self.last_undo = Some(UndoState {
                                backspaces_to_undo: repl.chars().count(),
                                restore_text: orig,
                                restore_layout: switch_layout.map(|_| active_lang),
                            });
                            self.push_context(used_stem, new_ends_sentence, curr_has_punct, false);
                            return Some(Correction {
                                backspaces,
                                replacement: repl,
                                switch_layout,
                                saved_keystrokes: 2,
                                kind: "Запятая",
                            });
                        }
                    }

                    // 12в. Двухсловные вводные: "к сожалению", "в общем", "честно говоря"...
                    if let (Some(w1), Some(l1)) = (p1, p1l.as_deref()) {
                        let is_intro2 = is_two_word_intro(l1, &curr_lower)
                            || (l1 == "может" && curr_lower == "быть" && p2.is_none());
                        if is_intro2 && !curr_has_punct {
                            let before_ok = p2l.as_deref().map_or(false, |w| !is_comma_guard(w));
                            let (orig, repl) = if before_ok {
                                (format!(" {w1} {raw_word} "), format!(", {w1} {candidate}, "))
                            } else {
                                (format!("{w1} {raw_word} "), format!("{w1} {candidate}, "))
                            };
                            let backspaces = orig.chars().count();
                            self.last_undo = Some(UndoState {
                                backspaces_to_undo: repl.chars().count(),
                                restore_text: orig,
                                restore_layout: switch_layout.map(|_| active_lang),
                            });
                            self.push_context(used_stem, new_ends_sentence, true, true);
                            return Some(Correction {
                                backspaces,
                                replacement: repl,
                                switch_layout,
                                saved_keystrokes: 2,
                                kind: "Запятая",
                            });
                        }

                        // 12г. Приветствия и обращения: "привет саша", "привет как", "спасибо бро"
                        if is_greeting(l1)
                            && (is_person_name(&curr_lower)
                                || is_address_word(&curr_lower)
                                || is_greeting_clause_start(&curr_lower))
                        {
                            let orig = format!("{w1} {raw_word} ");
                            let repl = format!("{w1}, {candidate} ");
                            let backspaces = orig.chars().count();
                            self.last_undo = Some(UndoState {
                                backspaces_to_undo: repl.chars().count(),
                                restore_text: orig,
                                restore_layout: switch_layout.map(|_| active_lang),
                            });
                            self.push_context(used_stem, new_ends_sentence, curr_has_punct, false);
                            return Some(Correction {
                                backspaces,
                                replacement: repl,
                                switch_layout,
                                saved_keystrokes: 2,
                                kind: "Запятая",
                            });
                        }

                        // 12д. "Да, я" / "Нет, не" / "Ладно, я" / "Ок, давай" в начале фразы
                        if n_prev == 1
                            && matches!(l1, "да" | "нет" | "ладно" | "ок" | "окей")
                            && is_yes_no_follow(&curr_lower)
                        {
                            let orig = format!("{w1} {raw_word} ");
                            let repl = format!("{w1}, {candidate} ");
                            let backspaces = orig.chars().count();
                            self.last_undo = Some(UndoState {
                                backspaces_to_undo: repl.chars().count(),
                                restore_text: orig,
                                restore_layout: switch_layout.map(|_| active_lang),
                            });
                            self.push_context(used_stem, new_ends_sentence, curr_has_punct, false);
                            return Some(Correction {
                                backspaces,
                                replacement: repl,
                                switch_layout,
                                saved_keystrokes: 2,
                                kind: "Запятая",
                            });
                        }
                    }

                    // 12е. Двухсловные составные союзы и "предлог + который"
                    if let (Some(w1), Some(l1), Some(l2)) = (p1, p1l.as_deref(), p2l.as_deref()) {
                        let compound = is_compound_conj(l1, &curr_lower)
                            || (is_preposition(l1) && is_kotory_form(&curr_lower));
                        if compound && !is_comma_guard(l2) {
                            let orig = format!(" {w1} {raw_word} ");
                            let repl = format!(", {w1} {candidate} ");
                            let backspaces = orig.chars().count();
                            let saved = if switch_layout.is_some() {
                                raw_word.chars().count() as u64 * 2 + 2
                            } else {
                                2
                            };
                            self.last_undo = Some(UndoState {
                                backspaces_to_undo: repl.chars().count(),
                                restore_text: orig,
                                restore_layout: switch_layout.map(|_| active_lang),
                            });
                            self.push_context(used_stem, new_ends_sentence, curr_has_punct, false);
                            return Some(Correction {
                                backspaces,
                                replacement: repl,
                                switch_layout,
                                saved_keystrokes: saved,
                                kind: "Запятая",
                            });
                        }
                    }

                    // 12ж. Одиночные союзы, относительные слова, контекстные "как" и "чем"
                    if let Some(l1) = p1l.as_deref() {
                        let prev_alpha = p1.map_or(false, |w| w.chars().all(|c| c.is_alphabetic()));
                        let is_conj = is_single_conj(&curr_lower, &cfg.mode, l1);
                        let prev_ok = !is_comma_guard(l1) && prev_alpha;
                        if is_conj && prev_ok && !(l1 == "потому" && curr_lower == "что") {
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
                                restore_text: orig,
                                restore_layout: switch_layout.map(|_| active_lang),
                            });
                            self.push_context(used_stem, new_ends_sentence, curr_has_punct, false);
                            return Some(Correction {
                                backspaces,
                                replacement: repl,
                                switch_layout,
                                saved_keystrokes: saved,
                                kind: "Запятая",
                            });
                        }
                    }
                }

                // 12з. Одиночные вводные слова ("кстати", "короче", "например", "конечно"...)
                let allow_single_intro = if curr_lower == "кажется" {
                    !matches!(
                        prev1_lower.as_deref(),
                        Some("мне" | "тебе" | "ему" | "ей" | "нам" | "вам" | "им" | "не" | "как" | "что")
                    )
                } else if curr_lower == "действительно" {
                    self.prev_words.is_empty()
                } else {
                    is_single_intro(&curr_lower) && prev1_lower.as_deref() != Some("не")
                };

                if allow_single_intro && !curr_has_punct {
                    let mid_sentence = !self.prev_words.is_empty() && !self.prev_word_ended_punct;
                    let wrap_left = mid_sentence
                        && prev1_lower
                            .as_deref()
                            .map_or(false, |w| !is_comma_guard(w) && w != "ну" && w != "очень");
                    let (orig, repl) = if wrap_left {
                        (format!(" {raw_word} "), format!(", {candidate}, "))
                    } else {
                        (format!("{raw_word} "), format!("{candidate}, "))
                    };
                    let backspaces = orig.chars().count();
                    self.last_undo = Some(UndoState {
                        backspaces_to_undo: repl.chars().count(),
                        restore_text: orig,
                        restore_layout: switch_layout.map(|_| active_lang),
                    });
                    self.push_context(used_stem, new_ends_sentence, true, true);
                    return Some(Correction {
                        backspaces,
                        replacement: repl,
                        switch_layout,
                        saved_keystrokes: 2,
                        kind: "Запятая",
                    });
                }
            }
        }

        // Обычная замена слова (если была)
        self.push_context_multi(&used_stem, new_ends_sentence, curr_has_punct, false);
        if candidate != raw_word {
            let saved = if switch_layout.is_some() {
                raw_word.chars().count() as u64 * 2
            } else {
                candidate.chars().count().abs_diff(raw_word.chars().count()) as u64 + 2
            };
            return self.make_word_corr(
                &raw_word,
                &candidate,
                switch_layout.map(|to| (to, active_lang)),
                saved,
                word_kind,
            );
        }

        None
    }

    fn make_word_corr(
        &mut self,
        raw_word: &str,
        desired: &str,
        layout_pair: Option<(LayoutLang, LayoutLang)>,
        saved_hint: u64,
        kind: &'static str,
    ) -> Option<Correction> {
        let orig = format!("{raw_word} ");
        let repl = format!("{desired} ");
        let backspaces = orig.chars().count();
        let saved = if saved_hint == 0 {
            repl.chars().count().saturating_sub(backspaces) as u64 + 1
        } else {
            saved_hint
        };
        let (switch_layout, restore_layout) = match layout_pair {
            Some((to, from)) => (Some(to), Some(from)),
            None => (None, None),
        };
        self.last_undo = Some(UndoState {
            backspaces_to_undo: repl.chars().count(),
            restore_text: orig,
            restore_layout,
        });
        Some(Correction {
            backspaces,
            replacement: repl,
            switch_layout,
            saved_keystrokes: saved,
            kind,
        })
    }

    fn push_context(&mut self, word: String, ends_sentence: bool, ended_punct: bool, auto_comma: bool) {
        if ends_sentence {
            self.prev_words.clear();
        } else {
            self.prev_words.push(word);
            if self.prev_words.len() > 4 {
                self.prev_words.remove(0);
            }
        }
        self.prev_word_ended_punct = ended_punct;
        self.prev_trailing_comma_inserted = auto_comma;
        self.sentence_start = ends_sentence;
    }

    fn push_context_multi(&mut self, phrase: &str, ends_sentence: bool, ended_punct: bool, auto_comma: bool) {
        if ends_sentence {
            self.prev_words.clear();
        } else {
            for part in phrase.split_whitespace() {
                self.prev_words.push(part.to_string());
            }
            while self.prev_words.len() > 4 {
                self.prev_words.remove(0);
            }
        }
        self.prev_word_ended_punct = ended_punct;
        self.prev_trailing_comma_inserted = auto_comma;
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
            0xBA => if shifted { ':' } else { ';' },
            0xBB => if shifted { '+' } else { '=' },
            0xBC => if shifted { '<' } else { ',' },
            0xBD => if shifted { '_' } else { '-' },
            0xBE => if shifted { '>' } else { '.' },
            0xBF => if shifted { '?' } else { '/' },
            0xC0 => if shifted { '~' } else { '`' },
            0xDB => if shifted { '{' } else { '[' },
            0xDD => if shifted { '}' } else { ']' },
            0xDE => if shifted { '"' } else { '\'' },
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
    (&s[..trimmed.len()], &s[trimmed.len()..])
}

fn is_cyrillic_only(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            let lc = c.to_lowercase().next().unwrap_or(c);
            ('а'..='я').contains(&lc) || lc == 'ё'
        })
}

fn is_all_caps_or_camel(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() >= 2 && chars.iter().all(|c| c.is_uppercase()) {
        return true;
    }
    chars.iter().skip(1).any(|c| c.is_uppercase())
}

fn has_triple_char(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    chars.windows(3).any(|w| w[0] == w[1] && w[1] == w[2])
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn apply_case_hint(source: &str, target: &str) -> String {
    if source.chars().next().map_or(false, |c| c.is_uppercase()) {
        capitalize_first(target)
    } else {
        target.to_string()
    }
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
    l.contains("://")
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
        || word.chars().any(|c| c.is_ascii_digit())
}

fn has_en_vowel(s: &str) -> bool {
    s.chars().any(|c| matches!(c.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u' | 'y'))
}

fn has_un_english_pattern(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        let a = bytes[i];
        let b = bytes[i + 1];
        if a == b'q' && b != b'u' {
            return true;
        }
        let pair = [a, b];
        if matches!(
            &pair,
            b"hj" | b"bj" | b"kj" | b"lj" | b"vj" | b"gj" | b"dj" | b"fj" | b"zj" | b"yj"
                | b"cj" | b"pj" | b"tj" | b"wj" | b"xj" | b"fh" | b"hf" | b"fd" | b"df"
                | b"vf" | b"gt" | b"gk" | b"pf" | b"bp" | b"kp" | b"gp" | b"vp" | b"zf"
                | b"zx" | b"xz" | b"vx" | b"xv" | b"bx" | b"cx" | b"dx" | b"fx" | b"gx"
                | b"hx" | b"kx" | b"lx" | b"mx" | b"px" | b"qx" | b"rx" | b"sx" | b"tx"
                | b"wx" | b"yx" | b"bq" | b"cq" | b"dq" | b"fq" | b"gq" | b"hq" | b"jq"
                | b"kq" | b"lq" | b"mq" | b"nq" | b"pq" | b"qq" | b"rq" | b"sq" | b"tq"
                | b"vq" | b"wq" | b"xq" | b"yq" | b"zq" | b"cv" | b"bv" | b"dv" | b"fv"
                | b"gv" | b"hv" | b"jv" | b"kv" | b"mv" | b"pv" | b"qv" | b"wv" | b"yv"
                | b"zv" | b"tk" | b"bk" | b"dk" | b"fk" | b"hk" | b"jk" | b"mk" | b"pk"
                | b"vk" | b"wk" | b"xk" | b"zk" | b"bz" | b"cz" | b"dz" | b"fz" | b"gz"
                | b"hz" | b"jz" | b"kz" | b"lz" | b"mz" | b"nz" | b"pz" | b"qz" | b"rz"
                | b"sz" | b"tz" | b"vz" | b"wz" | b"yy" | b"jj" | b"vv" | b"ww" | b"xx"
                | b"hh" | b"kk"
        ) {
            return true;
        }
    }
    false
}

fn should_convert_layout(raw: &str, alt: &str, active: LayoutLang, mode: &str, dict: &Dict) -> bool {
    let raw_l = raw.to_lowercase();
    let alt_l = alt.to_lowercase();
    let len = raw.chars().count();
    if len < 2 {
        return false;
    }

    match active {
        LayoutLang::En => {
            if is_known_english(&raw_l) || is_all_caps_or_camel(raw) {
                return false;
            }
            if is_known_mistyped_ru(&raw_l) {
                return true;
            }
            let alt_folded = fold_yo(&alt_l);
            let Some((_, rank)) = dict.info(&alt_folded) else {
                return false;
            };
            if raw_l.chars().any(|c| matches!(c, ',' | '.' | ';' | '\'' | '[' | ']' | '`'))
                && is_cyrillic_only(&alt_l)
                && len >= 3
            {
                return true;
            }
            if !raw_l.chars().all(|c| c.is_ascii_alphabetic()) {
                return false;
            }
            if !has_en_vowel(&raw_l) && rank <= 100_000 {
                return true;
            }
            if mode == "careful" {
                return false;
            }
            let max_rank = if mode == "bold" { 55_000 } else { 20_000 };
            if rank <= max_rank && has_un_english_pattern(&raw_l) {
                return true;
            }
            if mode == "bold"
                && len >= 2
                && matches!(
                    raw_l.as_str(),
                    "lf" | "lj" | "yf" | "pf" | "bp" | "jn" | "nt" | "nj" | "gj" | "cj"
                )
            {
                return true;
            }
            false
        }
        LayoutLang::Ru => {
            let raw_folded = fold_yo(&raw_l);
            if dict.info(&raw_folded).is_some() || is_protected_slang(&raw_l) {
                return false;
            }
            if is_known_english(&alt_l) && alt_l.len() >= 2 {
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
            | "gjxnb" | "cjdctv" | "njxysq" | "rjvgm.nth" | "rkfdbinf" | "dshf;tybt"
            | "xnjnj" | "rfrnj" | "ujhjl" | "dhtvz" | "yjxm" | "ltym" | "ghfdbkmyj"
            | "ytghfdbkmyj" | "pyf." | "levf." | "levftim" | "pf,sk" | "djpvj;yj" | "yflj"
            | "cegth" | "rhenj" | "rfqa" | "yfqc" | ",kz" | ",kznm" | "ceyf" | "gbpltw"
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
            | "who" | "did" | "its" | "put" | "say" | "she" | "too" | "vpn" | "dns" | "cpu"
            | "gpu" | "ram" | "ssd" | "hdd" | "usb" | "exe" | "zip" | "pdf" | "png" | "jpg"
            | "mp3" | "mp4" | "wav" | "flac" | "txt" | "csv" | "xml" | "svg" | "minecraft"
            | "server" | "stream" | "friend" | "python" | "video" | "music" | "screen"
    )
}

fn is_protected_slang(s: &str) -> bool {
    matches!(
        s,
        "хз" | "збс" | "пздц" | "изи" | "лол" | "кек" | "рофл" | "имба" | "кринж" | "вайб"
            | "чел" | "бро" | "го" | "ок" | "пон" | "поч" | "зач" | "скок" | "тож" | "ток"
            | "крч" | "ща" | "щас" | "мб" | "спс" | "пж" | "пжл" | "плз" | "норм" | "ладн"
            | "прив" | "дд" | "дв" | "ду" | "спкн" | "нр" | "см" | "обяз" | "тел" | "сек"
            | "мин" | "инфо" | "тип" | "типа" | "ваще" | "че" | "чё" | "чет" | "чёт" | "чо"
            | "лан" | "кайф" | "найс" | "бля" | "блять" | "блядь" | "нах" | "афк" | "нуб"
            | "лут" | "баг" | "фикс" | "рейд" | "топ" | "краш" | "нету"
    )
}

fn lookup_context_typo(prev: Option<&str>, word: &str) -> Option<&'static str> {
    if word == "посмтри" {
        if let Some(p) = prev {
            if matches!(
                p,
                "давай" | "давайте" | "мы" | "потом" | "завтра" | "вечером" | "там"
                    | "позже" | "щас" | "ща" | "сейчас" | "скоро" | "еще" | "ещё" | "заодно"
            ) {
                return Some("посмотрим");
            }
        }
        return Some("посмотри");
    }
    None
}

fn lookup_exact_ru_typo(s: &str) -> Option<&'static str> {
    match s {
        "блоя" | "блч" => Some("бля"),
        "блоять" => Some("блять"),
        "назуй" => Some("нахуй"),
        "озуеть" => Some("охуеть"),
        "пизлц" => Some("пиздец"),
        "опетчатки" => Some("опечатки"),
        "опетчатка" => Some("опечатка"),
        "опетчаток" => Some("опечаток"),
        "лутше" | "лучьше" => Some("лучше"),
        "правельно" => Some("правильно"),
        "запитую" => Some("запятую"),
        "посмтри" => Some("посмотри"),
        "пожалуста" | "пожалуйсто" => Some("пожалуйста"),
        "извени" => Some("извини"),
        "извените" => Some("извините"),
        "есле" => Some("если"),
        "кагда" => Some("когда"),
        "патаму" => Some("потому"),
        "превет" | "првиет" | "привеи" => Some("привет"),
        "сдесь" => Some("здесь"),
        "зделать" => Some("сделать"),
        "зделал" => Some("сделал"),
        "зделаю" => Some("сделаю"),
        "зделаем" => Some("сделаем"),
        "симпотичный" => Some("симпатичный"),
        "хочиш" | "хочеш" => Some("хочешь"),
        "можиш" | "можеш" => Some("можешь"),
        "будиш" | "будеш" => Some("будешь"),
        "знаеш" => Some("знаешь"),
        "думаеш" => Some("думаешь"),
        "понимаеш" => Some("понимаешь"),
        "видиш" => Some("видишь"),
        "слышиш" => Some("слышишь"),
        "скажиш" => Some("скажешь"),
        "посмотриш" => Some("посмотришь"),
        "чето" => Some("чё-то"),
        "както" => Some("как-то"),
        "чтото" => Some("что-то"),
        "ктото" => Some("кто-то"),
        "гдето" => Some("где-то"),
        "кудато" => Some("куда-то"),
        "почемуто" => Some("почему-то"),
        "какойто" => Some("какой-то"),
        "какаято" => Some("какая-то"),
        "какието" => Some("какие-то"),
        "вобще" => Some("вообще"),
        "вообщето" => Some("вообще-то"),
        _ => None,
    }
}

fn lookup_exact_ru_split(s: &str) -> Option<&'static str> {
    match s {
        "незнаю" => Some("не знаю"),
        "немогу" => Some("не могу"),
        "нехочу" => Some("не хочу"),
        "небуду" => Some("не буду"),
        "ненадо" => Some("не надо"),
        "небыло" => Some("не было"),
        "какдела" => Some("как дела"),
        "потомучто" => Some("потому что"),
        "такчто" => Some("так что"),
        "таккак" => Some("так как"),
        "какбудто" => Some("как будто"),
        "вобщем" => Some("в общем"),
        "всмысле" => Some("в смысле"),
        "серавно" => Some("всё равно"),
        _ => None,
    }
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
        _ => None,
    }
}

fn fix_past_gender(pronoun: &str, verb: &str) -> Option<&'static str> {
    match pronoun {
        "он" => match verb {
            "приехала" => Some("приехал"), "уехала" => Some("уехал"),
            "сказала" => Some("сказал"), "сделала" => Some("сделал"),
            "пошла" => Some("пошёл"), "пришла" => Some("пришёл"),
            "ушла" => Some("ушёл"), "нашла" => Some("нашёл"),
            "была" => Some("был"), "стала" => Some("стал"),
            "смогла" => Some("смог"), "хотела" => Some("хотел"),
            "думала" => Some("думал"), "знала" => Some("знал"),
            "видела" => Some("видел"), "слышала" => Some("слышал"),
            "взяла" => Some("взял"), "дала" => Some("дал"),
            "написала" => Some("написал"), "прочитала" => Some("прочитал"),
            "поняла" => Some("понял"), "решила" => Some("решил"),
            "забыла" => Some("забыл"), "увидела" => Some("увидел"),
            "получила" => Some("получил"), "открыла" => Some("открыл"),
            "закрыла" => Some("закрыл"), "устала" => Some("устал"),
            "уснула" => Some("уснул"), "вышла" => Some("вышел"),
            "вошла" => Some("вошёл"), "зашла" => Some("зашёл"),
            "ждала" => Some("ждал"), "жила" => Some("жил"),
            "купила" => Some("купил"), "позвонила" => Some("позвонил"),
            "ответила" => Some("ответил"), "спросила" => Some("спросил"),
            "проспала" => Some("проспал"), "опоздала" => Some("опоздал"),
            "успела" => Some("успел"), "поиграла" => Some("поиграл"),
            "играла" => Some("играл"), "работала" => Some("работал"),
            _ => None,
        },
        "она" => match verb {
            "приехал" => Some("приехала"), "уехал" => Some("уехала"),
            "сказал" => Some("сказала"), "сделал" => Some("сделала"),
            "пошел" | "пошёл" => Some("пошла"), "пришел" | "пришёл" => Some("пришла"),
            "ушел" | "ушёл" => Some("ушла"), "нашел" | "нашёл" => Some("нашла"),
            "был" => Some("была"), "стал" => Some("стала"),
            "смог" => Some("смогла"), "хотел" => Some("хотела"),
            "думал" => Some("думала"), "знал" => Some("знала"),
            "видел" => Some("видела"), "слышал" => Some("слышала"),
            "взял" => Some("взяла"), "дал" => Some("дала"),
            "написал" => Some("написала"), "прочитал" => Some("прочитала"),
            "понял" => Some("поняла"), "решил" => Some("решила"),
            "забыл" => Some("забыла"), "увидел" => Some("увидела"),
            "получил" => Some("получила"), "открыл" => Some("открыла"),
            "закрыл" => Some("закрыла"), "устал" => Some("устала"),
            "уснул" => Some("уснула"), "вышел" => Some("вышла"),
            "вошел" | "вошёл" => Some("вошла"), "зашел" | "зашёл" => Some("зашла"),
            "ждал" => Some("ждала"), "жил" => Some("жила"),
            "купил" => Some("купила"), "позвонил" => Some("позвонила"),
            "ответил" => Some("ответила"), "спросил" => Some("спросила"),
            "проспал" => Some("проспала"), "опоздал" => Some("опоздала"),
            "успел" => Some("успела"), "поиграл" => Some("поиграла"),
            "играл" => Some("играла"), "работал" => Some("работала"),
            _ => None,
        },
        _ => None,
    }
}

fn is_comma_guard(w: &str) -> bool {
    matches!(
        w,
        "и" | "или" | "да" | "ни" | "а" | "но" | "не" | "же" | "ли" | "бы" | "ведь"
            | "потому" | "так" | "того" | "тем" | "в" | "на" | "с" | "со" | "к" | "ко"
            | "о" | "об" | "обо" | "у" | "за" | "из" | "от" | "по" | "до" | "при" | "про"
            | "для" | "без"
    )
}

fn is_preposition(w: &str) -> bool {
    matches!(
        w,
        "в" | "с" | "со" | "к" | "ко" | "о" | "об" | "обо" | "у" | "за" | "из" | "от"
            | "по" | "до" | "на" | "про" | "при" | "для" | "без" | "над" | "под"
            | "между" | "перед" | "через"
    )
}

fn is_kotory_form(w: &str) -> bool {
    matches!(
        w,
        "который" | "которая" | "которое" | "которые" | "которого" | "которой"
            | "которым" | "которых" | "которую" | "которыми" | "котором"
    )
}

fn is_kak_trigger(prev: &str) -> bool {
    matches!(
        prev,
        "знаю" | "знаешь" | "знает" | "знаем" | "знаете" | "знают" | "понимаю"
            | "понимаешь" | "понял" | "поняла" | "вижу" | "видишь" | "видел" | "видела"
            | "скажи" | "скажите" | "расскажи" | "покажи" | "объясни" | "посмотри"
            | "смотри" | "помню" | "помнишь" | "слышал" | "слышала" | "чувствую"
            | "думаю" | "интересно" | "странно" | "круто" | "кажется" | "представь"
            | "глянь" | "проверь" | "узнай" | "спроси" | "увидел" | "услышал" | "узнал"
            | "напиши" | "реши" | "забыл" | "заметил"
    )
}

fn is_chem_trigger(prev: &str) -> bool {
    matches!(
        prev,
        "лучше" | "хуже" | "больше" | "меньше" | "раньше" | "позже" | "быстрее"
            | "медленнее" | "выше" | "ниже" | "круче" | "проще" | "сложнее" | "старше"
            | "младше" | "ближе" | "дальше" | "сильнее" | "слабее" | "дороже" | "дешевле"
            | "чаще" | "реже" | "важнее" | "легче" | "тяжелее" | "удобнее" | "красивее"
            | "интереснее" | "позднее" | "скорее" | "иначе" | "другой" | "другая"
            | "другое" | "другие"
    )
}

fn is_single_conj(w: &str, mode: &str, prev: &str) -> bool {
    let base = matches!(
        w,
        "но" | "а" | "что" | "чтобы" | "чтоб" | "если" | "хотя" | "хоть" | "однако"
            | "причем" | "причём" | "притом" | "зато" | "ведь" | "словно" | "будто"
            | "поскольку" | "ибо" | "поэтому"
    ) || is_kotory_form(w);
    if base {
        return true;
    }
    if w == "чем" && is_chem_trigger(prev) {
        return true;
    }
    if w == "как" {
        if is_kak_trigger(prev) {
            return true;
        }
        return mode == "bold"
            && !matches!(
                prev,
                "так" | "точно" | "такой" | "такая" | "такое" | "такие" | "прям" | "прямо"
                    | "вроде" | "почти" | "совсем" | "очень" | "просто" | "вот" | "как"
            );
    }
    if mode != "careful" {
        if matches!(w, "когда" | "где" | "куда" | "откуда" | "почему" | "зачем" | "отчего" | "кто" | "сколько") {
            return true;
        }
        if w == "пока" && !matches!(prev, "всем" | "ну" | "пока" | "до") {
            return true;
        }
    }
    false
}

fn is_compound_conj(w1: &str, w2: &str) -> bool {
    matches!(
        (w1, w2),
        ("потому", "что") | ("так", "как") | ("так", "что") | ("как", "будто")
            | ("потому", "как") | ("раз", "уж") | ("несмотря", "на") | ("оттого", "что")
            | ("прежде", "чем") | ("лишь", "бы") | ("только", "бы") | ("даже", "если")
            | ("как", "только") | ("пока", "не")
    )
}

fn is_three_word_conj(w2: &str, w1: &str, curr: &str) -> bool {
    matches!(
        (w2, w1, curr),
        ("для", "того", "чтобы")
            | ("из-за", "того", "что")
            | ("вместо", "того", "чтобы")
            | ("после", "того", "как")
            | ("до", "того", "как")
            | ("перед", "тем", "как")
    )
}

fn is_single_intro(w: &str) -> bool {
    matches!(
        w,
        "кстати" | "например" | "конечно" | "наверное" | "наверно" | "пожалуй"
            | "пожалуйста" | "во-первых" | "во-вторых" | "в-третьих" | "впрочем"
            | "видимо" | "очевидно" | "по-моему" | "по-твоему" | "по-вашему"
            | "безусловно" | "следовательно" | "короче" | "походу" | "вообще-то"
            | "вероятно"
    )
}

fn is_two_word_intro(w1: &str, w2: &str) -> bool {
    matches!(
        (w1, w2),
        ("к", "сожалению") | ("к", "счастью") | ("честно", "говоря") | ("короче", "говоря")
            | ("кроме", "того") | ("более", "того") | ("прежде", "всего")
            | ("между", "прочим") | ("таким", "образом") | ("как", "правило")
            | ("как", "минимум") | ("как", "максимум") | ("в", "общем") | ("в", "целом")
            | ("в", "итоге") | ("к", "примеру") | ("если", "честно") | ("по", "идее")
            | ("по", "сути") | ("скорее", "всего") | ("слава", "богу")
            | ("как", "видишь") | ("как", "знаешь") | ("само", "собой") | ("между", "нами")
    )
}

fn is_three_word_intro(w2: &str, w1: &str, curr: &str) -> bool {
    matches!(
        (w2, w1, curr),
        ("на", "самом", "деле")
            | ("по", "крайней", "мере")
            | ("в", "любом", "случае")
            | ("с", "одной", "стороны")
            | ("с", "другой", "стороны")
            | ("на", "мой", "взгляд")
            | ("судя", "по", "всему")
            | ("по", "правде", "говоря")
    )
}

fn is_greeting(w: &str) -> bool {
    matches!(
        w,
        "привет" | "хай" | "здарова" | "здорово" | "здравствуй" | "здравствуйте"
            | "пока" | "спасибо" | "благодарю" | "извини" | "извините" | "прости"
            | "простите" | "погоди" | "подожди" | "слушай" | "смотри" | "эй" | "алло"
    )
}

fn is_address_word(w: &str) -> bool {
    matches!(
        w,
        "бро" | "чел" | "чувак" | "друг" | "дружище" | "брат" | "братан" | "пацан"
            | "пацаны" | "ребят" | "ребята" | "народ" | "мам" | "мама" | "пап" | "папа"
    )
}

fn is_greeting_clause_start(w: &str) -> bool {
    matches!(
        w,
        "как" | "что" | "че" | "чё" | "где" | "куда" | "когда" | "почему" | "зачем"
            | "кто" | "ты" | "вы" | "я" | "мы" | "а" | "покажи" | "расскажи" | "скажи"
            | "подскажи" | "помоги" | "дай" | "чекни"
    )
}

fn is_yes_no_follow(w: &str) -> bool {
    matches!(
        w,
        "я" | "ты" | "он" | "она" | "мы" | "вы" | "они" | "это" | "не" | "конечно"
            | "правда" | "просто" | "уже" | "точно" | "может" | "наверное" | "наверно"
            | "вообще" | "давай" | "пошли" | "пойду" | "буду" | "сейчас" | "щас"
            | "потом" | "тогда" | "спасибо" | "хорошо" | "понял" | "понятно"
    )
}

fn lookup_yo(s: &str) -> Option<&'static str> {
    match s {
        "еще" => Some("ещё"), "зеленый" => Some("зелёный"), "черный" => Some("чёрный"),
        "желтый" => Some("жёлтый"), "теплый" => Some("тёплый"), "легкий" => Some("лёгкий"),
        "твердый" => Some("твёрдый"), "темный" => Some("тёмный"), "тяжелый" => Some("тяжёлый"),
        "дешевый" => Some("дешёвый"), "прием" => Some("приём"), "объем" => Some("объём"),
        "подъем" => Some("подъём"), "съем" => Some("съём"), "съемка" => Some("съёмка"),
        "идет" => Some("идёт"), "ждет" => Some("ждёт"), "поет" => Some("поёт"),
        "дает" => Some("даёт"), "встает" => Some("встаёт"), "пьет" => Some("пьёт"),
        "бьет" => Some("бьёт"), "льет" => Some("льёт"), "шьет" => Some("шьёт"),
        "живет" => Some("живёт"), "берет" => Some("берёт"), "ведет" => Some("ведёт"),
        "зовет" => Some("зовёт"), "несет" => Some("несёт"), "везет" => Some("везёт"),
        "течет" => Some("течёт"), "печет" => Some("печёт"), "ребенок" => Some("ребёнок"),
        "котенок" => Some("котёнок"), "елка" => Some("ёлка"), "еж" => Some("ёж"),
        "мед" => Some("мёд"), "лед" => Some("лёд"), "пес" => Some("пёс"),
        "счет" => Some("счёт"), "расчет" => Some("расчёт"), "отчет" => Some("отчёт"),
        "почет" => Some("почёт"), "полет" => Some("полёт"), "перелет" => Some("перелёт"),
        "самолет" => Some("самолёт"), "вертолет" => Some("вертолёт"), "пришел" => Some("пришёл"),
        "ушел" => Some("ушёл"), "пошел" => Some("пошёл"), "нашел" => Some("нашёл"),
        "зашел" => Some("зашёл"), "вдвоем" => Some("вдвоём"), "втроем" => Some("втроём"),
        "свое" => Some("своё"), "мое" => Some("моё"), "твое" => Some("твоё"),
        "ее" => Some("её"), "серьезный" => Some("серьёзный"), "серьезно" => Some("серьёзно"),
        "надежный" => Some("надёжный"), "актер" => Some("актёр"), "шофер" => Some("шофёр"),
        "костер" => Some("костёр"), "ковер" => Some("ковёр"), "орел" => Some("орёл"),
        "осел" => Some("осёл"), "козел" => Some("козёл"), "перекресток" => Some("перекрёсток"),
        "вперед" => Some("вперёд"), "учеба" => Some("учёба"), "ученый" => Some("учёный"),
        "прическа" => Some("причёска"), "прическу" => Some("причёску"), "щека" => Some("щёка"),
        "щетка" => Some("щётка"), "слезы" => Some("слёзы"),
        "черт" => Some("чёрт"), "жесткий" => Some("жёсткий"), "жестко" => Some("жёстко"),
        "почем" => Some("почём"), "причем" => Some("причём"), "намек" => Some("намёк"),
        "упрек" => Some("упрёк"), "тренажер" => Some("тренажёр"), "режиссер" => Some("режиссёр"),
        "долбоеб" => Some("долбоёб"), "уебок" => Some("уёбок"),
        _ => None,
    }
}

fn is_person_name(s: &str) -> bool {
    matches!(
        s,
        "саша" | "маша" | "даша" | "паша" | "вася" | "петя" | "коля" | "дима" | "ваня" | "аня"
            | "катя" | "лена" | "оля" | "юля" | "настя" | "вика" | "таня" | "света" | "алина"
            | "алиса" | "кристина" | "полина" | "софия" | "марина" | "ирина" | "елена" | "ольга"
            | "наталья" | "анна" | "мария" | "екатерина" | "виктория" | "ксения" | "дарья"
            | "александр" | "алексей" | "андрей" | "артем" | "артём" | "антон" | "борис"
            | "вадим" | "валентин" | "валерий" | "василий" | "виктор" | "владимир" | "владислав"
            | "вячеслав" | "геннадий" | "георгий" | "глеб" | "григорий" | "даниил" | "данил"
            | "даня" | "денис" | "дмитрий" | "евгений" | "егор" | "иван" | "игорь" | "илья"
            | "кирилл" | "константин" | "леонид" | "максим" | "марк" | "матвей" | "михаил"
            | "никита" | "николай" | "олег" | "павел" | "петр" | "пётр" | "роман" | "руслан"
            | "семен" | "семён" | "сергей" | "станислав" | "степан" | "тимофей" | "тимур"
            | "федор" | "фёдор" | "юрий" | "ярослав" | "жека" | "женя" | "вова" | "костя"
            | "степа" | "стёпа" | "толя" | "серега" | "серёга" | "леха" | "лёха" | "леша"
            | "лёша" | "антоха" | "рома" | "влад" | "ден" | "киря" | "лёня"
    )
}

fn is_name_or_city(s: &str) -> bool {
    is_person_name(s)
        || matches!(
            s,
            "россия" | "москва" | "москве" | "москву" | "питер" | "петербург" | "новосибирск"
                | "екатеринбург" | "казань" | "красноярск" | "самара" | "ростов" | "воронеж"
                | "краснодар" | "сочи" | "уфа" | "пермь" | "омск" | "томск" | "владивосток"
                | "иркутск" | "хабаровск" | "челябинск" | "тюмень" | "саратов" | "волгоград"
                | "барнаул" | "кемерово" | "ярославль" | "братск" | "тула" | "калининград"
                | "мурманск" | "новокузнецк" | "минск" | "алматы" | "астана"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vk_for_ru_char(c: char) -> (u32, bool) {
        match c {
            'ф' => (0x41, false), 'и' => (0x42, false), 'с' => (0x43, false), 'в' => (0x44, false),
            'у' => (0x45, false), 'а' => (0x46, false), 'п' => (0x47, false), 'р' => (0x48, false),
            'ш' => (0x49, false), 'о' => (0x4A, false), 'л' => (0x4B, false), 'д' => (0x4C, false),
            'ь' => (0x4D, false), 'т' => (0x4E, false), 'щ' => (0x4F, false), 'з' => (0x50, false),
            'й' => (0x51, false), 'к' => (0x52, false), 'ы' => (0x53, false), 'е' => (0x54, false),
            'г' => (0x55, false), 'м' => (0x56, false), 'ц' => (0x57, false), 'ч' => (0x58, false),
            'н' => (0x59, false), 'я' => (0x5A, false), 'ж' => (0xBA, false), 'б' => (0xBC, false),
            'ю' => (0xBE, false), 'ё' => (0xC0, false), 'х' => (0xDB, false), 'ъ' => (0xDD, false),
            'э' => (0xDE, false), '.' => (0xBF, false), ',' => (0xBF, true), '-' => (0xBD, false),
            _ => panic!("unmapped char in test: {c}"),
        }
    }

    fn simulate(phrase: &str, dict: &Dict) -> String {
        let cfg = AppConfig::default();
        let mut engine = TextEngine::default();
        let mut screen = String::new();
        for ch in phrase.chars() {
            if ch == ' ' {
                screen.push(' ');
                if let Some(corr) = engine.on_space(LayoutLang::Ru, &cfg, dict) {
                    for _ in 0..corr.backspaces {
                        screen.pop();
                    }
                    screen.push_str(&corr.replacement);
                }
            } else {
                let (vk, sh) = vk_for_ru_char(ch);
                engine.push_key(vk, sh, false, LayoutLang::Ru);
                screen.push(ch);
            }
        }
        screen
    }

    #[test]
    fn commas_and_ru_typos_work() {
        let dict = Dict::load();
        assert_eq!(simulate("я знаю что ", &dict), "я знаю, что ");
        assert_eq!(simulate("он сказал но ", &dict), "он сказал, но ");
        assert_eq!(simulate("я сделал потому что ", &dict), "я сделал, потому что ");
        assert_eq!(simulate("я сделал потомучто ", &dict), "я сделал, потому что ");
        assert_eq!(simulate("кстати ", &dict), "кстати, ");
        assert_eq!(simulate("кст ", &dict), "кстати, ");
        assert_eq!(simulate("крч ", &dict), "короче, ");
        assert_eq!(simulate("я кстати ", &dict), "я, кстати, ");
        assert_eq!(simulate("привет как дела ", &dict), "привет, как дела ");
        assert_eq!(simulate("привет саша ", &dict), "привет, Саша ");
        assert_eq!(simulate("не знаю как ", &dict), "не знаю, как ");
        assert_eq!(simulate("лучше чем ", &dict), "лучше, чем ");
        assert_eq!(simulate("мне кажется что ", &dict), "мне кажется, что ");
        assert_eq!(simulate("конечно же ", &dict), "конечно же ");
        assert_eq!(simulate("вобщем ", &dict), "в общем, ");
        assert_eq!(simulate("да я ", &dict), "да, я ");
        assert_eq!(simulate("я пришел для того чтобы ", &dict), "я пришёл, для того чтобы ");
        assert_eq!(simulate("блоя ", &dict), "бля ");
        assert_eq!(simulate("посмтри ", &dict), "посмотри ");
        assert_eq!(simulate("давай посмтри ", &dict), "давай посмотрим ");
        assert_eq!(simulate("лутше запитую ", &dict), "лучше запятую ");
    }
}
