use std::collections::HashMap;

const RU_RAW: &str = include_str!("../data/ru_dict.txt");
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
    words: Vec<String>,
    freqs: Vec<u64>,
    index: HashMap<String, u32>,
    deletes: HashMap<u64, Vec<u32>>,
    total_freq: u64,
}

impl Dict {
    pub fn load() -> Self {
        let mut words = Vec::with_capacity(150_000);
        let mut freqs = Vec::with_capacity(150_000);
        let mut index = HashMap::with_capacity(150_000);
        let mut deletes: HashMap<u64, Vec<u32>> = HashMap::with_capacity(520_000);
        let mut total_freq: u64 = 0;

        for line in RU_RAW.lines() {
            let mut it = line.split_whitespace();
            let Some(w_raw) = it.next() else { continue };
            let Some(f_raw) = it.next() else { continue };
            let Ok(freq) = f_raw.parse::<u64>() else { continue };
            if freq == 0 {
                continue;
            }
            let word = fold_yo(w_raw);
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

                let ph = hash_chars(prefix);
                let p_bucket = deletes.entry(ph).or_default();
                if p_bucket.last().copied() != Some(id) {
                    p_bucket.push(id);
                }

                // Удаления расстояния 1 (ловит лишние буквы, пропуски, замены, перестановки)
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

                // Удаления расстояния 2 только для частых длинных слов (экономит RAM)
                if char_len >= 5 && id < 20_000 {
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

    pub fn info(&self, word_lower: &str) -> Option<(u64, usize)> {
        let &id = self.index.get(word_lower)?;
        Some((self.freqs[id as usize], id as usize + 1))
    }

    pub fn suggest(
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

        // best: (weighted_score, raw_dist, freq, id)
        let mut best: Option<(f32, usize, u64, u32)> = None;
        let mut seen: Vec<u32> = Vec::with_capacity(96);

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

        // Лишняя буква в любой позиции слова (даже после PREFIX_LEN)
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

        // Перестановка соседних букв в любой позиции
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

        best.map(|(_, d, freq, id)| (self.words[id as usize].clone(), d, freq))
    }

    pub fn segment(&self, input_lower: &str, max_rank_long: usize) -> Option<String> {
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
                if prev_parts >= max_parts || (start == 0 && i == n) {
                    continue;
                }

                let slice: String = chars[start..i].iter().collect();
                let Some((freq, rank)) = self.info(&slice) else {
                    continue;
                };

                let allowed = match wlen {
                    1 => rank <= 600,
                    2 => rank <= 1_800,
                    3 => rank <= (max_rank_long / 2).max(5_000),
                    _ => rank <= max_rank_long,
                };
                if !allowed {
                    continue;
                }

                let penalty = if wlen == 1 {
                    -1.4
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
        if parts_count < 2 || (n as f64) / (parts_count as f64) < 2.5 {
            return None;
        }

        let mut parts = Vec::with_capacity(parts_count);
        let mut cur = n;
        while cur > 0 {
            let Some((_, prev, _)) = dp[cur] else {
                return None;
            };
            parts.push(chars[prev..cur].iter().collect::<String>());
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
    best: &mut Option<(f32, usize, u64, u32)>,
    id: u32,
) {
    if (id as usize) >= max_rank || seen.contains(&id) {
        return;
    }
    seen.push(id);

    let cand_chars: Vec<char> = words[id as usize].chars().collect();
    if cand_chars.len() < 2 || in_chars.len().abs_diff(cand_chars.len()) > max_dist {
        return;
    }

    let Some(d) = damerau_levenshtein_osa(in_chars, &cand_chars, max_dist) else {
        return;
    };
    if d == 0 {
        return;
    }

    let freq = freqs[id as usize];
    let w_cost = weighted_ru_edit_cost(in_chars, &cand_chars);
    let freq_log = (freq as f64 + 1.0).log10() as f32;
    let first_bonus = if cand_chars[0] == in_chars[0] { -0.15 } else { 0.0 };
    // Чем меньше score, тем лучше кандидат (учитываем ЙЦУКЕН-близость и частотность)
    let score = w_cost * 2.2 - freq_log * 0.48 + first_bonus;

    let replace = match *best {
        None => true,
        Some((best_score, _, _, _)) => score < best_score,
    };
    if replace {
        *best = Some((score, d, freq, id));
    }
}

fn ru_key_pos(c: char) -> Option<(f32, f32)> {
    match c {
        'ё' => Some((0.0, -0.5)),
        'й' => Some((1.0, 0.0)), 'ц' => Some((1.0, 1.0)), 'у' => Some((1.0, 2.0)),
        'к' => Some((1.0, 3.0)), 'е' => Some((1.0, 4.0)), 'н' => Some((1.0, 5.0)),
        'г' => Some((1.0, 6.0)), 'ш' => Some((1.0, 7.0)), 'щ' => Some((1.0, 8.0)),
        'з' => Some((1.0, 9.0)), 'х' => Some((1.0, 10.0)), 'ъ' => Some((1.0, 11.0)),
        'ф' => Some((2.0, 0.25)), 'ы' => Some((2.0, 1.25)), 'в' => Some((2.0, 2.25)),
        'а' => Some((2.0, 3.25)), 'п' => Some((2.0, 4.25)), 'р' => Some((2.0, 5.25)),
        'о' => Some((2.0, 6.25)), 'л' => Some((2.0, 7.25)), 'д' => Some((2.0, 8.25)),
        'ж' => Some((2.0, 9.25)), 'э' => Some((2.0, 10.25)),
        'я' => Some((3.0, 0.75)), 'ч' => Some((3.0, 1.75)), 'с' => Some((3.0, 2.75)),
        'м' => Some((3.0, 3.75)), 'и' => Some((3.0, 4.75)), 'т' => Some((3.0, 5.75)),
        'ь' => Some((3.0, 6.75)), 'б' => Some((3.0, 7.75)), 'ю' => Some((3.0, 8.75)),
        _ => None,
    }
}

fn is_adjacent(a: char, b: char) -> bool {
    let (Some((r1, c1)), Some((r2, c2))) = (ru_key_pos(a), ru_key_pos(b)) else {
        return false;
    };
    let dr = r1 - r2;
    let dc = c1 - c2;
    (dr * dr + dc * dc) <= 1.85
}

fn is_phonetic_pair(a: char, b: char) -> bool {
    matches!(
        (a, b),
        ('и', 'е') | ('е', 'и') | ('а', 'о') | ('о', 'а') | ('е', 'я') | ('я', 'е')
            | ('и', 'я') | ('я', 'и') | ('т', 'ч') | ('ч', 'т') | ('з', 'с') | ('с', 'з')
            | ('д', 'т') | ('т', 'д') | ('б', 'п') | ('п', 'б') | ('в', 'ф') | ('ф', 'в')
            | ('г', 'к') | ('к', 'г') | ('ж', 'ш') | ('ш', 'ж') | ('и', 'й') | ('й', 'и')
            | ('ь', 'ъ') | ('ъ', 'ь')
    )
}

fn extra_key_cost(typed: &[char], idx: usize) -> f32 {
    let ch = typed[idx];
    let left = idx.checked_sub(1).map(|i| typed[i]);
    let right = typed.get(idx + 1).copied();
    if left == Some(ch) || right == Some(ch) {
        0.45 // Случайное двойное нажатие
    } else if left.map_or(false, |l| is_adjacent(ch, l))
        || right.map_or(false, |r| is_adjacent(ch, r))
    {
        0.50 // Задел соседнюю клавишу (например, "блоя" -> "бля")
    } else {
        1.0
    }
}

fn weighted_ru_edit_cost(typed: &[char], cand: &[char]) -> f32 {
    let m = typed.len();
    let n = cand.len();
    let cols = n + 1;
    let mut dp = vec![0.0f32; (m + 1) * cols];

    for i in 1..=m {
        dp[i * cols] = dp[(i - 1) * cols] + extra_key_cost(typed, i - 1);
    }
    for j in 1..=n {
        dp[j] = dp[j - 1] + 0.78;
    }

    for i in 1..=m {
        for j in 1..=n {
            let sub_cost = if typed[i - 1] == cand[j - 1] {
                0.0
            } else if is_adjacent(typed[i - 1], cand[j - 1]) {
                0.60
            } else if is_phonetic_pair(typed[i - 1], cand[j - 1]) {
                0.68
            } else {
                1.0
            };

            let del = dp[(i - 1) * cols + j] + extra_key_cost(typed, i - 1);
            let ins = dp[i * cols + (j - 1)] + 0.78;
            let sub = dp[(i - 1) * cols + (j - 1)] + sub_cost;
            let mut v = del.min(ins).min(sub);

            if i > 1 && j > 1 && typed[i - 1] == cand[j - 2] && typed[i - 2] == cand[j - 1] {
                v = v.min(dp[(i - 2) * cols + (j - 2)] + 0.62);
            }
            dp[i * cols + j] = v;
        }
    }
    dp[m * cols + n]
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
    if d <= max_dist { Some(d) } else { None }
}
