use std::collections::HashMap;

use crate::engine::LayoutLang;

const RU_RAW: &str = include_str!("../data/ru_dict.txt");
const EN_RAW: &str = include_str!("../data/en_dict.txt");

const PREFIX_LEN: usize = 7;

#[inline]
fn hash_chars(chars: &[char]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &c in chars {
        h ^= c as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn fold_yo(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'ё' => out.push('е'),
            'Ё' => out.push('Е'),
            _ => out.push(c),
        }
    }
    out
}

pub struct Dict {
    ru: LangDict,
    en: LangDict,
}

impl Dict {
    pub fn load() -> Self {
        Self {
            ru: LangDict::from_raw(RU_RAW, true),
            en: LangDict::from_raw(EN_RAW, false),
        }
    }

    fn get(&self, lang: LayoutLang) -> &LangDict {
        match lang {
            LayoutLang::Ru => &self.ru,
            LayoutLang::En => &self.en,
        }
    }

    pub fn info(&self, word_lower: &str, lang: LayoutLang) -> Option<(u64, usize)> {
        self.get(lang).info(word_lower)
    }

    pub fn suggest(
        &self,
        input_lower: &str,
        lang: LayoutLang,
        max_dist: usize,
        max_rank: usize,
    ) -> Option<(String, usize, u64)> {
        self.get(lang).suggest(input_lower, max_dist, max_rank)
    }

    pub fn segment(
        &self,
        input_lower: &str,
        lang: LayoutLang,
        max_rank_long: usize,
    ) -> Option<String> {
        self.get(lang).segment(input_lower, max_rank_long)
    }
}

struct LangDict {
    words: Vec<String>,
    freqs: Vec<u64>,
    index: HashMap<String, u32>,
    deletes: HashMap<u64, Vec<u32>>,
    total_freq: u64,
}

impl LangDict {
    fn from_raw(raw: &str, fold_cyrillic_yo: bool) -> Self {
        let mut words = Vec::with_capacity(50_000);
        let mut freqs = Vec::with_capacity(50_000);
        let mut index = HashMap::with_capacity(50_000);
        let mut deletes: HashMap<u64, Vec<u32>> = HashMap::with_capacity(220_000);
        let mut total_freq: u64 = 0;

        for line in raw.lines() {
            let mut it = line.split_whitespace();
            let Some(w_raw) = it.next() else { continue };
            let Some(f_raw) = it.next() else { continue };
            let Ok(freq) = f_raw.parse::<u64>() else { continue };
            if freq == 0 {
                continue;
            }
            let word = if fold_cyrillic_yo {
                fold_yo(w_raw)
            } else {
                w_raw.to_string()
            };
            if index.contains_key(&word) {
                continue;
            }

            let id = words.len() as u32;
            let chars: Vec<char> = word.chars().collect();
            let char_len = chars.len();
            words.push(word.clone());
            freqs.push(freq);
            index.insert(word, id);
            total_freq = total_freq.saturating_add(freq);

            if char_len >= 3 {
                let p_len = char_len.min(PREFIX_LEN);
                let prefix = &chars[..p_len];

                // Хэш самого префикса (ловит опечатки и вставки после PREFIX_LEN)
                let ph = hash_chars(prefix);
                let p_bucket = deletes.entry(ph).or_default();
                if p_bucket.last().copied() != Some(id) {
                    p_bucket.push(id);
                }

                // Удаления расстояния 1
                let mut tmp: Vec<char> = Vec::with_capacity(p_len);
                for i in 0..p_len {
                    tmp.clear();
                    tmp.extend_from_slice(&prefix[..i]);
                    tmp.extend_from_slice(&prefix[i + 1..]);
                    let h = hash_chars(&tmp);
                    let bucket = deletes.entry(h).or_default();
                    if bucket.last().copied() != Some(id) {
                        bucket.push(id);
                    }
                }

                // Удаления расстояния 2 только для длинных частых слов (экономия RAM)
                if char_len >= 5 && id < 25_000 {
                    let mut tmp2: Vec<char> = Vec::with_capacity(p_len);
                    for i in 0..p_len {
                        for j in (i + 1)..p_len {
                            tmp2.clear();
                            for (k, &ch) in prefix.iter().enumerate() {
                                if k != i && k != j {
                                    tmp2.push(ch);
                                }
                            }
                            let h = hash_chars(&tmp2);
                            let bucket = deletes.entry(h).or_default();
                            if bucket.last().copied() != Some(id) {
                                bucket.push(id);
                            }
                        }
                    }
                }
            }
        }

        Self {
            words,
            freqs,
            index,
            deletes,
            total_freq: total_freq.max(1),
        }
    }

    fn info(&self, word_lower: &str) -> Option<(u64, usize)> {
        let &id = self.index.get(word_lower)?;
        Some((self.freqs[id as usize], id as usize + 1))
    }

    fn suggest(
        &self,
        input_lower: &str,
        max_dist: usize,
        max_rank: usize,
    ) -> Option<(String, usize, u64)> {
        let in_chars: Vec<char> = input_lower.chars().collect();
        let in_len = in_chars.len();
        if in_len < 3 {
            return None;
        }
        let p_len = in_len.min(PREFIX_LEN);
        let prefix = &in_chars[..p_len];

        let mut queries: Vec<u64> = Vec::with_capacity(32);
        queries.push(hash_chars(prefix));

        let mut tmp: Vec<char> = Vec::with_capacity(p_len);
        for i in 0..p_len {
            tmp.clear();
            tmp.extend_from_slice(&prefix[..i]);
            tmp.extend_from_slice(&prefix[i + 1..]);
            queries.push(hash_chars(&tmp));
        }

        if max_dist >= 2 {
            let mut tmp2: Vec<char> = Vec::with_capacity(p_len);
            for i in 0..p_len {
                for j in (i + 1)..p_len {
                    tmp2.clear();
                    for (k, &ch) in prefix.iter().enumerate() {
                        if k != i && k != j {
                            tmp2.push(ch);
                        }
                    }
                    queries.push(hash_chars(&tmp2));
                }
            }
        }

        let mut best: Option<(usize, bool, u64, u32)> = None;
        let mut seen: Vec<u32> = Vec::with_capacity(64);

        for h in queries {
            if let Some(bucket) = self.deletes.get(&h) {
                for &id in bucket {
                    eval_candidate(
                        &self.words,
                        &self.freqs,
                        &in_chars,
                        max_dist,
                        max_rank,
                        &mut seen,
                        &mut best,
                        id,
                    );
                }
            }
        }

        // Лишняя буква в любой позиции слова
        for i in 0..in_len {
            let mut del = String::with_capacity(input_lower.len());
            for (k, &ch) in in_chars.iter().enumerate() {
                if k != i {
                    del.push(ch);
                }
            }
            if let Some(&id) = self.index.get(&del) {
                eval_candidate(
                    &self.words,
                    &self.freqs,
                    &in_chars,
                    max_dist,
                    max_rank,
                    &mut seen,
                    &mut best,
                    id,
                );
            }
        }

        // Перестановка соседних букв в любой позиции (включая границу PREFIX_LEN)
        for i in 0..in_len.saturating_sub(1) {
            if in_chars[i] != in_chars[i + 1] {
                let mut sw = String::with_capacity(input_lower.len());
                for (k, &ch) in in_chars.iter().enumerate() {
                    if k == i {
                        sw.push(in_chars[i + 1]);
                    } else if k == i + 1 {
                        sw.push(in_chars[i]);
                    } else {
                        sw.push(ch);
                    }
                }
                if let Some(&id) = self.index.get(&sw) {
                    eval_candidate(
                        &self.words,
                        &self.freqs,
                        &in_chars,
                        max_dist,
                        max_rank,
                        &mut seen,
                        &mut best,
                        id,
                    );
                }
            }
        }

        best.map(|(d, _, freq, id)| (self.words[id as usize].clone(), d, freq))
    }

    fn segment(&self, input_lower: &str, max_rank_long: usize) -> Option<String> {
        let chars: Vec<char> = input_lower.chars().collect();
        let n = chars.len();
        if n < 5 || n > 40 {
            return None;
        }

        let mut dp: Vec<Option<(f64, usize, usize)>> = vec![None; n + 1];
        dp[0] = Some((0.0, 0, 0));
        let total = self.total_freq as f64;
        let max_parts = if n >= 12 { 4 } else { 3 };

        for i in 1..=n {
            let max_word = i.min(20);
            for wlen in 1..=max_word {
                let start = i - wlen;
                let Some((prev_score, _, prev_parts)) = dp[start] else {
                    continue;
                };
                if prev_parts >= max_parts {
                    continue;
                }
                if start == 0 && i == n {
                    continue;
                }

                let slice: String = chars[start..i].iter().collect();
                let Some((freq, rank)) = self.info(&slice) else {
                    continue;
                };

                let allowed = match wlen {
                    1 => rank <= 800,
                    2 => rank <= 1_800,
                    3 => rank <= (max_rank_long / 2).max(4_000),
                    _ => rank <= max_rank_long,
                };
                if !allowed {
                    continue;
                }

                let penalty = if wlen == 1 {
                    -1.35
                } else if wlen == 2 {
                    -0.55
                } else {
                    -0.25
                };
                let score = prev_score + (freq as f64 / total).log10() + penalty;

                let replace = match dp[i] {
                    None => true,
                    Some((best_score, _, _)) => score > best_score,
                };
                if replace {
                    dp[i] = Some((score, start, prev_parts + 1));
                }
            }
        }

        let (_, _, parts_count) = dp[n]?;
        if parts_count < 2 {
            return None;
        }
        if (n as f64) / (parts_count as f64) < 2.5 {
            return None;
        }

        let mut parts = Vec::with_capacity(parts_count);
        let mut cur = n;
        while cur > 0 {
            let Some((_, prev, _)) = dp[cur] else {
                return None;
            };
            let s: String = chars[prev..cur].iter().collect();
            parts.push(s);
            cur = prev;
        }
        parts.reverse();
        Some(parts.join(" "))
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_candidate(
    words: &[String],
    freqs: &[u64],
    in_chars: &[char],
    max_dist: usize,
    max_rank: usize,
    seen: &mut Vec<u32>,
    best: &mut Option<(usize, bool, u64, u32)>,
    id: u32,
) {
    if (id as usize) >= max_rank {
        return;
    }
    if seen.contains(&id) {
        return;
    }
    seen.push(id);

    let cand_chars: Vec<char> = words[id as usize].chars().collect();
    if cand_chars.len() < 2 {
        return;
    }
    if in_chars.len().abs_diff(cand_chars.len()) > max_dist {
        return;
    }

    if let Some(d) = damerau_levenshtein_osa(in_chars, &cand_chars, max_dist) {
        if d == 0 {
            return;
        }
        let freq = freqs[id as usize];
        let same_first = cand_chars[0] == in_chars[0];
        let replace = match *best {
            None => true,
            Some((bd, b_first, bf, _)) => {
                d < bd
                    || (d == bd && same_first && !b_first && freq.saturating_mul(3) >= bf)
                    || (d == bd && same_first == b_first && freq > bf)
            }
        };
        if replace {
            *best = Some((d, same_first, freq, id));
        }
    }
}

fn damerau_levenshtein_osa(a: &[char], b: &[char], max_dist: usize) -> Option<usize> {
    let m = a.len();
    let n = b.len();
    if m.abs_diff(n) > max_dist {
        return None;
    }
    if m == 0 {
        return Some(n);
    }
    if n == 0 {
        return Some(m);
    }

    let mut prev_prev = vec![0usize; n + 1];
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];

    for i in 1..=m {
        curr[0] = i;
        let mut row_min = i;
        for j in 1..=n {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            let mut v = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(prev_prev[j - 2] + 1);
            }
            curr[j] = v;
            if v < row_min {
                row_min = v;
            }
        }
        if row_min > max_dist {
            return None;
        }
        std::mem::swap(&mut prev_prev, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }

    let d = prev[n];
    if d <= max_dist {
        Some(d)
    } else {
        None
    }
}
