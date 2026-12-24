import os
import sys
import urllib.request

URLS = {
    "ru": "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/ru/ru_50k.txt",
    "en": "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/en/en_50k.txt",
}

RU_SINGLE_OK = {"в", "с", "к", "о", "у", "и", "а", "я"}
EN_SINGLE_OK = {"a", "i"}
MAX_WORDS = 50000


def fold_yo(word: str) -> str:
    return word.replace("ё", "е").replace("Ё", "Е")


def is_ru_word(word: str) -> bool:
    return all("а" <= ch <= "я" for ch in word)


def is_en_word(word: str) -> bool:
    return word.isascii() and word.isalpha()


def download_text(url: str) -> str:
    req = urllib.request.Request(url, headers={"User-Agent": "RemKeys-Builder/1.0"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        data = resp.read()
    return data.decode("utf-8-sig")


def build_dict(lang: str, out_path: str) -> None:
    print(f"Downloading {lang} dictionary...")
    text = download_text(URLS[lang])
    counts: dict[str, int] = {}

    for line in text.splitlines():
        parts = line.strip().split()
        if len(parts) < 2:
            continue
        word = parts[0].lower()
        try:
            freq = int(parts[1])
        except ValueError:
            continue
        if freq <= 0 or len(word) > 32:
            continue

        if lang == "ru":
            word = fold_yo(word)
            if not is_ru_word(word):
                continue
            if len(word) == 1 and word not in RU_SINGLE_OK:
                continue
        else:
            if not is_en_word(word):
                continue
            if len(word) == 1 and word not in EN_SINGLE_OK:
                continue

        counts[word] = counts.get(word, 0) + freq

    items = sorted(counts.items(), key=lambda kv: kv[1], reverse=True)[:MAX_WORDS]
    if len(items) < 10000:
        raise RuntimeError(f"Dictionary for {lang} looks too small: {len(items)} words")

    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        for word, freq in items:
            f.write(f"{word} {freq}\n")

    size_kb = os.path.getsize(out_path) / 1024
    print(f"Saved {out_path}: {len(items)} words ({size_kb:.1f} KB)")


def main() -> int:
    out_dir = os.path.join("src-tauri", "data")
    os.makedirs(out_dir, exist_ok=True)
    build_dict("ru", os.path.join(out_dir, "ru_dict.txt"))
    build_dict("en", os.path.join(out_dir, "en_dict.txt"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
