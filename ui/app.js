const invoke = window.__TAURI__ ? window.__TAURI__.core.invoke : async () => null;
const listen = window.__TAURI__ ? window.__TAURI__.event.listen : async () => {};

let cfg = null;
let audioCtx = null;
let lastFixKind = "—";

const SOUND_PRESETS = [
  { id: "juicy", name: "Сочная", desc: "Глухой и плотный удар", freq: 210, q: 1.8, decay: 0.065, wave: "triangle" },
  { id: "mech", name: "Механика", desc: "Чёткий щелчок свитча", freq: 1150, q: 3.2, decay: 0.04, wave: "square" },
  { id: "creamy", name: "Кремовая", desc: "Гладкая, без звона", freq: 310, q: 1.2, decay: 0.07, wave: "sine" },
  { id: "clicky", name: "Щёлкающая", desc: "Звонкий щелчок на каждой клавише", freq: 1650, q: 4.5, decay: 0.032, wave: "sawtooth" },
  { id: "deep", name: "Глубокая", desc: "Низкая и тяжёлая", freq: 135, q: 1.4, decay: 0.09, wave: "triangle" },
  { id: "typewriter", name: "Печатная машинка", desc: "Отрывистый металлический стук", freq: 820, q: 5.0, decay: 0.045, wave: "square" },
  { id: "crisp", name: "Чёткая", desc: "Короткая и сухая", freq: 680, q: 2.5, decay: 0.03, wave: "triangle" },
  { id: "button", name: "Кнопка", desc: "Как хороший переключатель", freq: 520, q: 2.0, decay: 0.038, wave: "sine" },
  { id: "quiet", name: "Тихая", desc: "Мягкая, для ночи", freq: 190, q: 0.9, decay: 0.05, wave: "sine" },
  { id: "bubbles", name: "Пузырьки", desc: "Лёгкий поп-эффект", freq: 440, q: 3.8, decay: 0.06, wave: "sine" },
];

const COLOR_PRESETS = [
  "#f5f5f7", "#c4b5fd", "#60a5fa", "#34d399", "#fde047", "#fb923c", "#f472b6", "#f87171"
];

const KB_ROWS = [
  ["й", "ц", "у", "к", "е", "н", "г", "ш", "щ", "з", "х", "ъ"],
  ["ф", "ы", "в", "а", "п", "р", "о", "л", "д", "ж", "э"],
  ["я", "ч", "с", "м", "и", "т", "ь", "б", "ю"],
  [" "]
];

const EN_TO_RU_KEY = {
  q:"й", w:"ц", e:"у", r:"к", t:"е", y:"н", u:"г", i:"ш", o:"щ", p:"з", "[":"х", "]":"ъ",
  a:"ф", s:"ы", d:"в", f:"а", g:"п", h:"р", j:"о", k:"л", l:"д", ";":"ж", "'":"э",
  z:"я", x:"ч", c:"с", v:"м", b:"и", n:"т", m:"ь", ",":"б", ".":"ю"
};

const MODE_DESCS = {
  careful: "Только явные ошибки и проверенные слова",
  balance: "Оптимальный баланс между точностью и активностью",
  bold: "Исправляет больше, но иногда придётся отменять двойным Shift"
};

async function init() {
  const brandSub = document.querySelector(".brand-sub");
  if (brandSub) brandSub.textContent = "Умный ввод · v0.2.1";

  buildKeyboard();
  buildSoundPresets();
  buildColorDots();
  bindNavigation();
  bindAccordions();
  bindWindowControls();

  cfg = await invoke("get_config");
  if (!cfg) return;
  applyThemeAndEco();
  syncUI();
  bindControls();

  const stats = await invoke("get_stats");
  if (stats) renderStats(stats);

  await listen("config-updated", (e) => {
    if (e.payload) {
      cfg = e.payload;
      applyThemeAndEco();
      syncUI();
    }
  });

  await listen("stats-updated", async () => {
    const s = await invoke("get_stats");
    if (s) renderStats(s);
  });

  await listen("fix-kind", (e) => {
    if (e.payload) {
      lastFixKind = e.payload;
      updateHomeSummary();
    }
  });

  await listen("key-pulse", (e) => {
    pulseKey(e.payload);
  });
}

function buildKeyboard() {
  const host = document.getElementById("liveKeyboard");
  host.innerHTML = "";
  for (const row of KB_ROWS) {
    const rowEl = document.createElement("div");
    rowEl.className = "kb-row";
    for (const k of row) {
      const key = document.createElement("div");
      key.className = k === " " ? "kb-key space" : "kb-key";
      key.dataset.key = k;
      key.textContent = k === " " ? "Пробел" : k;
      rowEl.appendChild(key);
    }
    host.appendChild(rowEl);
  }
}

function pulseKey(ch) {
  if (!ch) return;
  const mapped = EN_TO_RU_KEY[ch] || ch;
  const el = document.querySelector(`.kb-key[data-key="${CSS.escape(mapped)}"]`);
  if (!el) return;
  el.classList.add("hit");
  clearTimeout(el._t);
  el._t = setTimeout(() => el.classList.remove("hit"), 160);
}

function renderStats(stats) {
  document.getElementById("kpiFixes").textContent = stats.total_fixes;
  document.getElementById("kpiSaved").textContent = stats.saved_keystrokes;
  document.getElementById("kpiUndone").textContent = stats.undone_fixes;
  const total = stats.total_fixes + stats.undone_fixes;
  const pct = total === 0 ? 100 : Math.round((stats.total_fixes / total) * 100);
  document.getElementById("kpiAccuracy").textContent = `${pct}%`;

  const chart = document.getElementById("dailyChart");
  chart.innerHTML = "";
  const days = stats.last_7_days || [];
  const maxVal = Math.max(1, ...days.map((d) => d[1]));
  for (const [label, count] of days) {
    const col = document.createElement("div");
    col.className = "chart-col";
    const pctH = Math.round((count / maxVal) * 100);
    col.innerHTML = `
      <div class="chart-bar-area">
        <div class="chart-bar" style="height:${count === 0 ? 6 : Math.max(12, pctH)}%" title="${label}: ${count}"></div>
      </div>
      <div class="chart-lbl">${label}</div>
    `;
    chart.appendChild(col);
  }
}

function bindNavigation() {
  document.querySelectorAll(".nav-item").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll(".nav-item").forEach((b) => b.classList.remove("active"));
      document.querySelectorAll(".tab-panel").forEach((p) => p.classList.remove("active"));
      btn.classList.add("active");
      document.getElementById(`tab-${btn.dataset.tab}`).classList.add("active");
    });
  });
}

function bindAccordions() {
  document.querySelectorAll(".acc-head").forEach((head) => {
    head.addEventListener("click", () => {
      head.parentElement.classList.toggle("open");
    });
  });
}

function bindWindowControls() {
  document.getElementById("btnMin").addEventListener("click", () => invoke("minimize_main_window"));
  document.getElementById("btnClose").addEventListener("click", () => invoke("hide_to_tray"));
}

function buildSoundPresets() {
  const grid = document.getElementById("soundPresetGrid");
  grid.innerHTML = "";
  for (const p of SOUND_PRESETS) {
    const card = document.createElement("button");
    card.className = "preset-card";
    card.dataset.id = p.id;
    card.innerHTML = `<div class="preset-name">${p.name}</div><div class="preset-desc">${p.desc}</div>`;
    card.addEventListener("click", () => {
      cfg.sound_preset = p.id;
      syncUI();
      playPresetPreview(p);
      save();
    });
    grid.appendChild(card);
  }
}

function playPresetPreview(preset) {
  try {
    if (!audioCtx) audioCtx = new (window.AudioContext || window.webkitAudioContext)();
    const now = audioCtx.currentTime;
    const osc = audioCtx.createOscillator();
    const gain = audioCtx.createGain();
    const filter = audioCtx.createBiquadFilter();

    const pitchFactor = 0.7 + (cfg.sound_pitch / 100) * 0.7;
    const jitter = 1 + ((Math.random() - 0.5) * 0.16 * (cfg.sound_liveliness / 100));
    const lenFactor = 0.6 + (cfg.sound_length / 100) * 1.1;
    const vol = Math.max(0.02, (cfg.sound_volume / 100) * 0.25);

    osc.type = preset.wave;
    osc.frequency.setValueAtTime(preset.freq * pitchFactor * jitter, now);
    osc.frequency.exponentialRampToValueAtTime(Math.max(55, preset.freq * 0.35 * pitchFactor), now + preset.decay * lenFactor);

    filter.type = "bandpass";
    filter.frequency.value = preset.freq * 1.6 * pitchFactor;
    filter.Q.value = preset.q;

    gain.gain.setValueAtTime(vol, now);
    gain.gain.exponentialRampToValueAtTime(0.001, now + preset.decay * lenFactor);

    osc.connect(filter);
    filter.connect(gain);
    gain.connect(audioCtx.destination);

    osc.start(now);
    osc.stop(now + preset.decay * lenFactor + 0.02);
  } catch (_) {}
}

function buildColorDots() {
  const wrap = document.getElementById("colorDots");
  wrap.innerHTML = "";
  for (const hex of COLOR_PRESETS) {
    const dot = document.createElement("button");
    dot.className = "color-dot";
    dot.style.background = hex;
    dot.dataset.color = hex;
    dot.addEventListener("click", () => {
      cfg.anim_color = hex;
      updateAnimPreview(true);
      syncUI();
      save();
    });
    wrap.appendChild(dot);
  }
}

function applyThemeAndEco() {
  let resolved = cfg.theme;
  if (resolved === "system") {
    resolved = window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  document.documentElement.dataset.theme = resolved;
  document.documentElement.dataset.eco = cfg.eco_mode ? "true" : "false";
}

function updateHomeSummary() {
  if (!cfg) return;
  const modeLabel = { careful: "Бережно", balance: "Баланс", bold: "Смело" }[cfg.mode] || "Баланс";
  const commasLabel = cfg.rule_commas ? "вкл" : "выкл";
  const disabledProgs = (cfg.programs || []).filter((p) => !p.enabled).length;
  document.getElementById("homeSummary").textContent =
    `Режим: ${modeLabel} · Запятые: ${commasLabel} · Исключений: ${disabledProgs} · Последнее: ${lastFixKind}`;
}

function syncUI() {
  const pauseBtn = document.getElementById("pauseBtn");
  const statusText = document.getElementById("statusText");
  pauseBtn.classList.toggle("paused", cfg.paused);
  statusText.textContent = cfg.paused ? "На паузе" : "Активно";

  document.querySelectorAll("input[data-bind]").forEach((el) => {
    el.checked = Boolean(cfg[el.dataset.bind]);
  });

  document.querySelectorAll("input[data-range]").forEach((el) => {
    el.value = cfg[el.dataset.range];
  });
  document.getElementById("valVolume").textContent = `${cfg.sound_volume}%`;

  setSeg("modeSeg", cfg.mode);
  document.getElementById("modeDesc").textContent = MODE_DESCS[cfg.mode] || "";
  setSeg("themeSeg", cfg.theme);
  setSeg("langSeg", cfg.language);
  setSeg("animTypeSeg", cfg.anim_type);

  updateHomeSummary();

  document.querySelectorAll(".preset-card").forEach((c) => {
    c.classList.toggle("selected", c.dataset.id === cfg.sound_preset);
  });

  document.querySelectorAll(".color-dot").forEach((d) => {
    d.classList.toggle("active", d.dataset.color === cfg.anim_color);
  });

  updateAnimPreview(false);
  renderMyWords();
  renderShortcuts();
  renderPrograms();
}

function setSeg(id, val) {
  document.querySelectorAll(`#${id} button`).forEach((b) => {
    b.classList.toggle("active", b.dataset.value === val);
  });
}

function updateAnimPreview(replay) {
  const word = document.getElementById("animPreviewWord");
  document.documentElement.style.setProperty("--anim-accent", cfg.anim_color || "#f5f5f7");
  const dur = (1.15 - (cfg.anim_speed / 100) * 0.8).toFixed(2);
  word.style.setProperty("--fx-dur", `${dur}s`);
  if (!replay) return;
  word.className = "";
  void word.offsetWidth;
  if (cfg.anim_type !== "none") {
    word.classList.add(`fx-${cfg.anim_type}`);
  }
}

function renderMyWords() {
  const host = document.getElementById("myWordsList");
  host.innerHTML = "";
  (cfg.my_words || []).forEach((w, idx) => {
    const chip = document.createElement("span");
    chip.className = "chip";
    chip.innerHTML = `<span></span><button title="Удалить">×</button>`;
    chip.querySelector("span").textContent = w;
    chip.querySelector("button").addEventListener("click", () => {
      cfg.my_words.splice(idx, 1);
      syncUI();
      save();
    });
    host.appendChild(chip);
  });
}

function renderShortcuts() {
  const host = document.getElementById("shortcutsList");
  host.innerHTML = "";
  (cfg.shortcuts || []).forEach((s, idx) => {
    const chip = document.createElement("span");
    chip.className = "chip";
    chip.innerHTML = `<span></span><button title="Удалить">×</button>`;
    chip.querySelector("span").textContent = `${s.trigger} → ${s.expansion}`;
    chip.querySelector("button").addEventListener("click", () => {
      cfg.shortcuts.splice(idx, 1);
      syncUI();
      save();
    });
    host.appendChild(chip);
  });
}

function renderPrograms() {
  const host = document.getElementById("programsList");
  host.innerHTML = "";
  (cfg.programs || []).forEach((p, idx) => {
    const row = document.createElement("div");
    row.className = "setting-row";
    row.innerHTML = `
      <div>
        <div class="row-title"></div>
        <div class="card-sub"></div>
      </div>
      <div style="display:flex;align-items:center;gap:10px;">
        <label class="toggle"><input type="checkbox" ${p.enabled ? "checked" : ""} /><span class="slider"></span></label>
      </div>
    `;
    row.querySelector(".row-title").textContent = p.label;
    row.querySelector(".card-sub").textContent = p.subtitle || p.exe;
    row.querySelector("input").addEventListener("change", (e) => {
      cfg.programs[idx].enabled = e.target.checked;
      save();
    });
    host.appendChild(row);
  });
}

function bindControls() {
  document.getElementById("pauseBtn").addEventListener("click", () => {
    cfg.paused = !cfg.paused;
    syncUI();
    save();
  });

  document.getElementById("resetStatsBtn").addEventListener("click", async () => {
    const s = await invoke("reset_stats");
    if (s) renderStats(s);
  });

  document.querySelectorAll("input[data-bind]").forEach((el) => {
    el.addEventListener("change", () => {
      cfg[el.dataset.bind] = el.checked;
      applyThemeAndEco();
      syncUI();
      save();
    });
  });

  document.querySelectorAll("input[data-range]").forEach((el) => {
    el.addEventListener("input", () => {
      cfg[el.dataset.range] = Number(el.value);
      if (el.dataset.range === "sound_volume") {
        document.getElementById("valVolume").textContent = `${cfg.sound_volume}%`;
      }
      if (el.dataset.range === "anim_hue" || el.dataset.range === "anim_saturation") {
        cfg.anim_color = `hsl(${cfg.anim_hue}, ${cfg.anim_saturation}%, 72%)`;
        updateAnimPreview(false);
      }
    });
    el.addEventListener("change", () => {
      if (el.dataset.range.startsWith("anim_")) updateAnimPreview(true);
      save();
    });
  });

  bindSeg("modeSeg", (val) => { cfg.mode = val; });
  bindSeg("themeSeg", (val) => { cfg.theme = val; applyThemeAndEco(); });
  bindSeg("langSeg", (val) => { cfg.language = val; });
  bindSeg("animTypeSeg", (val) => { cfg.anim_type = val; updateAnimPreview(true); });

  document.getElementById("animPreviewBox").addEventListener("click", () => updateAnimPreview(true));

  document.getElementById("addMyWordBtn").addEventListener("click", () => {
    const input = document.getElementById("myWordInput");
    const val = input.value.trim();
    if (!val) return;
    if (!cfg.my_words.includes(val)) cfg.my_words.push(val);
    input.value = "";
    syncUI();
    save();
  });

  document.getElementById("addShortcutBtn").addEventListener("click", () => {
    const t = document.getElementById("scTrigger");
    const e = document.getElementById("scExpansion");
    const trigger = t.value.trim();
    const expansion = e.value.trim();
    if (!trigger || !expansion) return;
    cfg.shortcuts.push({ trigger, expansion });
    t.value = "";
    e.value = "";
    syncUI();
    save();
  });

  document.getElementById("addProgBtn").addEventListener("click", () => {
    const input = document.getElementById("progExeInput");
    const exe = input.value.trim().toLowerCase();
    if (!exe) return;
    const normalized = exe.endsWith(".exe") ? exe : `${exe}.exe`;
    cfg.programs.push({
      id: normalized,
      label: normalized.replace(".exe", ""),
      exe: normalized,
      subtitle: "Пользовательский процесс",
      enabled: false
    });
    input.value = "";
    syncUI();
    save();
  });
}

function bindSeg(id, onPick) {
  document.querySelectorAll(`#${id} button`).forEach((btn) => {
    btn.addEventListener("click", () => {
      onPick(btn.dataset.value);
      syncUI();
      save();
    });
  });
}

async function save() {
  try {
    await invoke("save_app_config", { newConfig: cfg });
  } catch (_) {}
}

window.addEventListener("DOMContentLoaded", init);
