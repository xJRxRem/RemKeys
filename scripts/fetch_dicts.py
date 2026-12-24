import os
import sys
import urllib.request

RU_FREQ_URL = "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/ru/ru_full.txt"
RU_VALID_URL = "https://raw.githubusercontent.com/danakt/russian-words/master/russian.txt"

RU_SINGLE_OK = {"в", "с", "к", "о", "у", "и", "а", "я"}
MAX_WORDS = 150_000

# Гарантированно оставляем разговорные слова, сленг и мат с высоким весом
SPOKEN_BOOST = {
    "бля": 420_000,
    "блять": 360_000,
    "блядь": 240_000,
    "сука": 320_000,
    "суки": 120_000,
    "нахуй": 260_000,
    "похуй": 220_000,
    "нихуя": 170_000,
    "хуй": 240_000,
    "хуйня": 230_000,
    "хуево": 140_000,
    "хуевый": 120_000,
    "хуевая": 100_000,
    "охуеть": 190_000,
    "ахуеть": 160_000,
    "охуенно": 170_000,
    "ахуенно": 130_000,
    "охуенный": 110_000,
    "пиздец": 310_000,
    "пизда": 170_000,
    "пиздеть": 120_000,
    "пиздит": 110_000,
    "спиздить": 95_000,
    "спиздили": 90_000,
    "пиздато": 110_000,
    "пиздатый": 95_000,
    "ебать": 250_000,
    "ебаный": 160_000,
    "ебаная": 130_000,
    "ебаное": 120_000,
    "еблан": 130_000,
    "заебал": 180_000,
    "заебала": 140_000,
    "заебали": 150_000,
    "заебись": 200_000,
    "уебан": 110_000,
    "уебок": 110_000,
    "долбоеб": 150_000,
    "мудак": 140_000,
    "гандон": 110_000,
    "пидор": 120_000,
    "пидорас": 110_000,
    "шлюха": 95_000,
    "тварь": 110_000,
    "хер": 140_000,
    "херня": 180_000,
    "жопа": 150_000,
    "срать": 110_000,
    "обосраться": 90_000,
    "блин": 280_000,
    "фигня": 170_000,
    "офигеть": 140_000,
    "пипец": 130_000,
    "капец": 120_000,
    "жесть": 150_000,
    "кринж": 120_000,
    "вайб": 110_000,
    "чел": 200_000,
    "бро": 160_000,
    "краш": 85_000,
    "имба": 95_000,
    "рофл": 90_000,
    "кек": 80_000,
    "топ": 160_000,
    "кайф": 140_000,
    "найс": 130_000,
    "норм": 220_000,
    "катка": 95_000,
    "тимейт": 95_000,
    "тиммейт": 95_000,
    "лут": 110_000,
    "рейд": 110_000,
    "баг": 120_000,
    "фикс": 90_000,
    "апгрейд": 85_000,
    "чекни": 95_000,
    "дискорд": 100_000,
    "стим": 95_000,
    "телега": 110_000,
    "видос": 120_000,
    "типа": 260_000,
    "крч": 150_000,
    "ваще": 150_000,
    "щас": 210_000,
    "ща": 130_000,
    "че": 260_000,
    "чет": 130_000,
    "чо": 120_000,
    "хз": 180_000,
    "збс": 110_000,
    "пздц": 110_000,
    "изи": 110_000,
    "лол": 120_000,
    "афк": 95_000,
    "лан": 110_000,
    "пон": 110_000,
    "хейт": 90_000,
    "донат": 95_000,
    "скин": 100_000,
    "скины": 95_000,
    "стрим": 100_000,
    "клан": 95_000,
    "сквад": 90_000,
    "нуб": 95_000,
    "читер": 95_000,
    "лаги": 95_000,
    "лагает": 100_000,
    "пинг": 95_000,
    "фпс": 100_000,
    "чат": 130_000,
    "акк": 95_000,
    "сервер": 110_000,
    "мапа": 85_000,
    "опечатка": 95_000,
    "опечатки": 95_000,
    "опечаток": 85_000,
    "посмотри": 280_000,
    "посмотрим": 240_000,
    "лучше": 350_000,
    "правильно": 260_000,
    "запятую": 110_000,
    "запятая": 100_000,
    "запятые": 100_000,
}

# Не пускаем частые опечатки внутрь словаря
BLOCKLIST = {
    "блоя", "блоять", "блч", "посмтри", "опетчатки", "опетчатка", "опетчаток",
    "лутше", "лучьше", "правельно", "запитую", "пожалуста", "пожалуйсто",
    "извени", "извените", "есле", "кагда", "вобщем", "вобще", "превет",
    "првиет", "сдесь", "зделать", "зделал", "зделаю", "зделаем", "серавно",
    "незнаю", "немогу", "нехочу", "небуду", "ненадо", "небыло", "какдела",
    "потомучто", "такчто", "таккак", "какбудто", "хочиш", "можиш", "будиш",
    "знаеш", "думаеш", "понимаеш", "видиш", "слышиш", "хочеш", "можеш",
    "будеш", "скажиш", "посмотриш", "симпотичный", "назуй", "озуеть", "пизлц",
}


def fold_yo(word: str) -> str:
    return word.replace("ё", "е").replace("Ё", "Е")


def is_ru_word(word: str) -> bool:
    return bool(word) and all("а" <= ch <= "я" for ch in word)


def download_bytes(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "RemKeys-Builder/2.0"})
    with urllib.request.urlopen(req, timeout=90) as resp:
        return resp.read()


def load_valid_russian_forms() -> set[str]:
    print("Downloading valid Russian forms (danakt/russian-words)...")
    try:
        raw = download_bytes(RU_VALID_URL)
        text = raw.decode("windows-1251", errors="ignore")
    except Exception as exc:
        print(f"Warning: could not download russian.txt ({exc}), using frequency list only")
        return set()

    valid: set[str] = set()
    for line in text.splitlines():
        w = fold_yo(line.strip().lower())
        if len(w) <= 32 and is_ru_word(w):
            valid.add(w)
    print(f"Loaded {len(valid)} valid Russian wordforms")
    return valid


def build_ru_dict(out_path: str) -> None:
    valid_forms = load_valid_russian_forms()
    print("Downloading Russian frequency list (OpenSubtitles 2018 ru_full)...")
    freq_raw = download_bytes(RU_FREQ_URL).decode("utf-8-sig", errors="ignore")

    counts: dict[str, int] = {}
    for line in freq_raw.splitlines():
        parts = line.strip().split()
        if len(parts) < 2:
            continue
        word = fold_yo(parts[0].lower())
        if len(word) > 32 or not is_ru_word(word):
            continue
        if len(word) == 1 and word not in RU_SINGLE_OK:
            continue
        if word in BLOCKLIST:
            continue
        try:
            freq = int(parts[1])
        except ValueError:
            continue
        if freq <= 0:
            continue
        # Если база словоформ загрузилась — отсеиваем опечатки из субтитров
        if valid_forms and word not in valid_forms and word not in SPOKEN_BOOST:
            continue
        counts[word] = counts.get(word, 0) + freq

    for w, boost_freq in SPOKEN_BOOST.items():
        fw = fold_yo(w.lower())
        if fw not in BLOCKLIST:
            counts[fw] = max(counts.get(fw, 0), boost_freq)

    items = sorted(counts.items(), key=lambda kv: kv[1], reverse=True)[:MAX_WORDS]
    if len(items) < 20_000:
        raise RuntimeError(f"Russian dictionary looks too small: {len(items)} words")

    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        for word, freq in items:
            f.write(f"{word} {freq}\n")

    size_kb = os.path.getsize(out_path) / 1024
    print(f"Saved {out_path}: {len(items)} words ({size_kb:.1f} KB)")


def main() -> int:
    out_dir = os.path.join("src-tauri", "data")
    os.makedirs(out_dir, exist_ok=True)
    build_ru_dict(os.path.join(out_dir, "ru_dict.txt"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
