const $ = (s) => document.querySelector(s);
const id = new URLSearchParams(location.search).get("id");
if (!id) location.href = "/";

const api = {
  async req(method, path, body) {
    const r = await fetch(`/api${path}`, {
      method,
      body: body ? JSON.stringify(body) : undefined,
      headers: body ? { "Content-Type": "application/json" } : {},
    });
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
    return r.status === 204 ? null : r.json();
  },
  get: (p) => api.req("GET", p),
  post: (p, b) => api.req("POST", p, b),
  patch: (p, b) => api.req("PATCH", p, b),
  del: (p) => api.req("DELETE", p),
};

function toast(msg, err = false) {
  let el = document.querySelector(".toast");
  if (!el) { el = document.createElement("div"); el.className = "toast"; document.body.appendChild(el); }
  el.textContent = msg; el.classList.toggle("error", err); el.classList.add("show");
  clearTimeout(el._t); el._t = setTimeout(() => el.classList.remove("show"), 4000);
}
const fmt = (ms) => ms ? `${Math.floor(ms / 60000)}:${String(Math.round(ms / 1000) % 60).padStart(2, "0")}` : "";
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

let project = null;
const player = $("#player");

async function load() {
  const { project: p } = await api.get(`/projects/${id}`);
  project = p;
  $("#title").textContent = p.title || p.id.slice(0, 8);
  $("#export-btn").disabled = !p.working_audio;
  document.title = `${p.title || "project"} — karaoke-maker`;
  $("#meta-artist").value = p.artist || "";
  $("#meta-title").value = p.title || "";
  $("#lyr-artist").value = p.artist || "";
  $("#lyr-title").value = p.title || "";
  renderBadges();
  renderSources();
  await loadLyrics();
  await renderSubs();
  renderTheme();
  resumeJobWatch();
}

function renderBadges() {
  const b = $("#badges");
  const items = [];
  if (project.working_audio) items.push(["audio", 1]);
  if (project.instrumental) items.push(["stems", 1]);
  if (project.vocals) items.push(["vocals stem", 1]);
  if (project.lyrics_file) items.push(["lyrics", 1]);
  if (project.subtitles_file) items.push(["subtitles", 1]);
  b.innerHTML = items.map(([t, on]) => `<span class="badge${on ? " on" : ""}">${t}</span>`).join("");
}

function fileUrl(rel) { return `/api/projects/${id}/files/${rel}`; }

function setPlayerSource(v) {
  const rel = v === "working" ? project.working_audio : project[v];
  if (rel) player.src = fileUrl(rel);
}

function renderSources() {
  const sel = $("#source-select");
  const has = { working: !!project.working_audio, instrumental: !!project.instrumental, vocals: !!project.vocals };
  [...sel.options].forEach((o) => { o.disabled = !has[o.value]; });
  if (!has[sel.value]) sel.value = has.working ? "working" : has.instrumental ? "instrumental" : "vocals";
  const src = has[sel.value] ? sel.value : null;
  if (src) player.src = fileUrl(project[src === "working" ? "working_audio" : src]);
  syncPipeBtns();
}

// Buttons double as cancel while their job runs: activeJobs[kind] = job_id.
const activeJobs = {};
function syncPipeBtns() {
  const sep = $("#sep-btn");
  sep.disabled = !project?.working_audio && !activeJobs.sep;
  sep.textContent = activeJobs.sep ? "Cancel" : project?.instrumental ? "Re-separate" : "Separate stems";
  const asr = $("#asr-btn");
  asr.textContent = activeJobs.asr ? "Cancel" : "Auto-subtitles";
  const exp = $("#export-btn");
  exp.textContent = activeJobs.export ? "Cancel" : "⇩ Build .zip";
  exp.disabled = !project?.working_audio && !activeJobs.export;
}
function clearJob(kind) {
  delete activeJobs[kind];
  syncPipeBtns();
}

$("#source-select").addEventListener("change", () => setPlayerSource($("#source-select").value));
$("#meta-save").addEventListener("click", async () => {
  try {
    await api.patch(`/projects/${id}`, { title: $("#meta-title").value, artist: $("#meta-artist").value });
    toast("Saved"); load();
  } catch (e) { toast(e.message, true); }
});

// ---- export (zip job with real packing progress) ----

$("#export-btn").addEventListener("click", async () => {
  const btn = $("#export-btn"), bar = $("#export-progress");
  if (activeJobs.export) {
    try { await api.post(`/jobs/${activeJobs.export}/cancel`, {}); } catch (e) { toast(e.message, true); }
    return;
  }
  try {
    const { job_id } = await api.post(`/projects/${id}/export`, {});
    activeJobs.export = job_id;
    syncPipeBtns();
    watchJob(job_id, bar, () => {
      clearJob("export");
      location.href = `/api/projects/${id}/export?job_id=${job_id}`;
    }, () => { clearJob("export"); }, () => { clearJob("export"); });
  } catch (e) {
    toast(e.message, true);
  }
});

// ---- pipeline jobs ----

const watchedJobs = new Set();

function watchJob(jobId, bar, onDone, onError, onCancel) {
  if (watchedJobs.has(jobId)) return;
  watchedJobs.add(jobId);
  bar.hidden = false;
  const fill = bar.querySelector("div");
  let label = bar.parentElement.querySelector(".job-label");
  if (!label) {
    label = document.createElement("span");
    label.className = "meta job-label";
    bar.after(label);
  }
  const copyBtn = () => {
    let b = bar.parentElement.querySelector(".job-copy");
    if (!b) {
      b = document.createElement("button");
      b.className = "ghost job-copy";
      b.type = "button";
      bar.after(b);
    }
    return b;
  };
  let finished = false;
  const show = (progress, stage) => {
    if (typeof progress === "number") fill.style.width = `${Math.round(progress * 100)}%`;
    const pct = typeof progress === "number" ? ` — ${Math.round(progress * 100)}%` : "";
    label.textContent = stage ? `${stage}${pct}` : "";
    if (stage) $("#job-status").textContent = stage;
  };
  const finish = (ok, err, cancelled) => {
    if (finished) return;
    finished = true;
    clearInterval(poll);
    es.close();
    if (cancelled) {
      label.textContent = "cancelled";
      $("#job-status").textContent = "";
      const cp = bar.parentElement.querySelector(".job-copy");
      if (cp) cp.hidden = true;
      (onCancel || onDone) && (onCancel || onDone)();
      return;
    }
    if (ok) {
      label.textContent = "done";
      $("#job-status").textContent = "";
      const cp = bar.parentElement.querySelector(".job-copy");
      if (cp) cp.hidden = true;
      toast("Done"); onDone && onDone();
    } else {
      const msg = err || "unknown";
      label.textContent = `failed: ${msg}`;
      label.classList.add("job-err");
      $("#job-status").textContent = "";
      const cp = copyBtn();
      cp.hidden = false;
      cp.textContent = "copy error";
      cp.onclick = () => {
        navigator.clipboard?.writeText(msg).then(() => {
          cp.textContent = "copied";
          setTimeout(() => { cp.textContent = "copy error"; }, 1500);
        });
      };
      toast(`Job failed: ${msg}`, true);
      onError && onError(err);
    }
  };
  const applyJob = (job) => {
    if (job.status === "done") return finish(true);
    if (job.status === "error") return finish(false, job.error);
    if (job.status === "cancelled") return finish(false, null, true);
    show(job.progress, job.status === "queued" ? "queued" : job.stage);
  };
  $("#job-status").textContent = "starting…";
  const es = new EventSource(`/api/jobs/events?job_id=${jobId}`);
  es.addEventListener("job", (ev0) => {
    const ev = JSON.parse(ev0.data);
    if (ev.update.type === "progress") {
      show(ev.update.progress, ev.update.stage);
    } else if (ev.update.type === "done") {
      finish(true);
    } else if (ev.update.type === "error") {
      finish(false, ev.update.error);
    } else if (ev.update.type === "cancelled") {
      finish(false, null, true);
    }
  });
  es.onerror = () => { if (!finished) $("#job-status").textContent = "reconnecting…"; };
  const poll = setInterval(() => {
    api.get(`/jobs/${jobId}`).then((d) => applyJob(d.job)).catch(() => {});
  }, 2500);
  api.get(`/jobs/${jobId}`).then((d) => applyJob(d.job)).catch(() => {});
}

async function resumeJobWatch() {
  try {
    const { jobs } = await api.get("/jobs");
    const mine = (jobs || []).filter((j) => j.project_id === id);
    const active = mine
      .filter((j) => j.status === "queued" || j.status === "running")
      .sort((a, b) => b.created_at - a.created_at)[0];
    if (active) {
      const kindKey = { separation: "sep", transcribe: "asr", export: "export" }[active.kind];
      const barFor = { transcribe: $("#asr-progress"), export: $("#export-progress") }[active.kind] || $("#sep-progress");
      if (kindKey) activeJobs[kindKey] = active.id;
      syncPipeBtns();
      if (["separation", "transcribe", "export"].includes(active.kind)) {
        watchJob(active.id, barFor, () => {
          clearJob(kindKey);
          if (active.kind === "export") {
            location.href = `/api/projects/${id}/export?job_id=${active.id}`;
          } else load();
        }, () => { clearJob(kindKey); }, () => { clearJob(kindKey); load(); });
      }
      return;
    }
    const failed = mine
      .filter((j) => j.status === "error" && Date.now() / 1000 - j.created_at < 3600)
      .sort((a, b) => b.created_at - a.created_at)[0];
    if (failed && ["separation", "transcribe", "export"].includes(failed.kind)) {
      const bar = { transcribe: $("#asr-progress"), export: $("#export-progress") }[failed.kind] || $("#sep-progress");
      let label = bar.parentElement.querySelector(".job-label");
      if (!label) {
        label = document.createElement("span");
        label.className = "meta job-label";
        bar.after(label);
      }
      label.textContent = `failed: ${failed.error || "unknown"}`;
      label.classList.add("job-err");
      const cp = document.createElement("button");
      cp.className = "ghost job-copy";
      cp.type = "button";
      cp.textContent = "copy error";
      cp.onclick = () => {
        navigator.clipboard?.writeText(failed.error || "unknown").then(() => {
          cp.textContent = "copied";
          setTimeout(() => { cp.textContent = "copy error"; }, 1500);
        });
      };
      bar.after(cp);
    }
  } catch {}
}

$("#sep-btn").addEventListener("click", async () => {
  if (activeJobs.sep) {
    try { await api.post(`/jobs/${activeJobs.sep}/cancel`, {}); } catch (e) { toast(e.message, true); }
    return;
  }
  try {
    const { job_id } = await api.post(`/projects/${id}/separate`, {
      quality: $("#quality").value,
      allow_cpu: $("#sep-allow-cpu")?.checked || false,
    });
    activeJobs.sep = job_id;
    syncPipeBtns();
    watchJob(job_id, $("#sep-progress"),
      () => { clearJob("sep"); load(); },
      () => { clearJob("sep"); },
      () => { clearJob("sep"); load(); });
  } catch (e) { toast(e.message, true); }
});

$("#asr-btn").addEventListener("click", async () => {
  if (activeJobs.asr) {
    try { await api.post(`/jobs/${activeJobs.asr}/cancel`, {}); } catch (e) { toast(e.message, true); }
    return;
  }
  const body = {
    model: $("#asr-model").value,
    device: $("#asr-device").value,
    diarize: $("#asr-diarize").checked,
  };
  try {
    const { job_id } = await api.post(`/projects/${id}/transcribe`, body);
    activeJobs.asr = job_id;
    syncPipeBtns();
    watchJob(job_id, $("#asr-progress"),
      async () => { clearJob("asr"); await load(); },
      () => { clearJob("asr"); },
      async () => { clearJob("asr"); await load(); });
  } catch (e) { toast(e.message, true); }
});

// ---- subtitles ----

async function renderSubs() {
  const info = $("#subs-info");
  const exports = $("#subs-exports");
  if (!project.subtitles_file) { info.textContent = ""; exports.hidden = true; return; }
  try {
    const data = await api.get(`/projects/${id}/files/subtitles.json`);
    const segs = data.segments || [];
    const spk = data.speakers?.length ? `, ${data.speakers.length} speakers` : "";
    info.textContent = `${segs.length} segments${spk} (model: ${data.model || "?"})`;
    exports.hidden = false;
    exports.querySelectorAll("a.badge").forEach((a) => { a.href = `/api/projects/${id}/subtitles?format=${a.dataset.fmt}`; });
  } catch { info.textContent = "subtitles file missing"; }
}
$("#subs-as-lyrics").addEventListener("click", async () => {
  try {
    const r = await api.post(`/projects/${id}/subtitles/as-lyrics`);
    toast(`ASR lyrics saved (${r.words} words)`);
    load();
  } catch (e) { toast(e.message, true); }
});

// ---- lyrics ----

let lyricWords = null, lyricLines = null, lyricSpeakers = [];

function buildLines(words) {
  const lines = [];
  let cur = null, lastEnd = -1, len = 0;
  const flush = () => { if (cur) { lines.push(cur); cur = null; len = 0; } };
  for (const w of words) {
    if (w.line_timed) {
      flush();
      lines.push({ start: w.start, words: [w] });
      lastEnd = w.end;
      continue;
    }
    const needBreak = w.line_start || w.start - lastEnd > 0.8 || (cur && len + w.text.length + 1 > 110);
    if (cur && needBreak) flush();
    if (!cur) cur = { start: w.start, words: [] };
    cur.words.push(w);
    len += w.text.length + 1;
    lastEnd = w.end;
  }
  flush();
  return lines;
}

async function loadLyrics() {
  lyricWords = null; lyricLines = null; lyricSpeakers = [];
  $("#lyr-clear").hidden = true;
  $("#lyr-status").textContent = "";
  renderSpeakerColors();
  if (!project.lyrics_file) {
    $("#lyr-status").textContent = "No lyrics — find some above.";
    return;
  }
  try {
    const data = await api.get(`/projects/${id}/files/lyrics.json`);
    lyricWords = data.words || [];
    lyricLines = buildLines(lyricWords);
    lyricSpeakers = [...new Set(lyricWords.map((w) => w.speaker).filter(Boolean))].sort();
    $("#lyr-clear").hidden = false;
    $("#lyr-status").textContent = `Lyrics: ${data.provider || "?"} · ${lyricWords.length} words${lyricSpeakers.length ? ` · ${lyricSpeakers.length} speakers` : ""}`;
    renderSpeakerColors();
  } catch {
    $("#lyr-status").textContent = "Lyrics file missing.";
  }
}

const SPEAKER_PALETTE = ["#ff2b2b", "#2f7bff", "#22c55e", "#ff9f1c", "#a855f7", "#00c2ff", "#ff5cb1", "#8aff0a"];

function speakerColorMap() {
  const kt = project.karaoke_theme || {};
  const saved = kt.speakers || {};
  const accent = kt.accent || "#ff2b2b";
  const map = {};
  lyricSpeakers.forEach((sp, i) => {
    map[sp] = saved[sp] || SPEAKER_PALETTE[i % SPEAKER_PALETTE.length] || accent;
  });
  return map;
}

function renderSpeakerColors() {
  const box = $("#speaker-colors");
  box.innerHTML = "";
  box.hidden = lyricSpeakers.length === 0;
  const colors = speakerColorMap();
  for (const sp of lyricSpeakers) {
    const wrap = document.createElement("label");
    wrap.className = "chk";
    wrap.innerHTML = `<span class="meta">${esc(sp)}</span><input type="color" value="${colors[sp]}" data-spk="${esc(sp)}">`;
    wrap.querySelector("input").addEventListener("input", (e) => {
      colors[sp] = e.target.value;
      saveKaraokeTheme({ speakers: colors });
    });
    box.appendChild(wrap);
  }
}

let lyrResults = [], lyrSel = -1;

function timingInfo(r) {
  const ws = r.words || [];
  const voices = new Set(ws.map((w) => w.speaker).filter(Boolean)).size;
  if (!ws.length) return { label: "no timing", rank: 0, words: 0, voices };
  if (ws.every((w) => w.line_timed)) return { label: "line timing", rank: 1, words: ws.length, voices };
  const avgDur = ws.reduce((a, w) => a + (w.end - w.start), 0) / ws.length;
  const avgLen = ws.reduce((a, w) => a + w.text.length, 0) / ws.length;
  const parts = [avgDur < 0.3 || avgLen <= 3 ? "syllable timing" : "word timing"];
  return { label: parts.join(" · "), rank: 2, words: ws.length, dur: ws[ws.length - 1].end - ws[0].start, voices };
}

function renderLyrResults() {
  const ul = $("#lyr-results");
  ul.innerHTML = "";
  lyrResults.forEach(({ r, info }, i) => {
    const li = document.createElement("li");
    li.className = "lyr-item" + (i === lyrSel ? " sel" : "");
    const stats = [`${info.words} words`];
    if (info.dur) stats.push(fmt(info.dur * 1000));
    li.innerHTML = `
      <div class="li-main">
        <div class="li-badges">
          <span class="badge on">${esc(r.provider)}</span>
          <span class="badge ${info.rank === 2 ? "on" : ""}">${esc(info.label)}</span>
          ${info.voices > 1 ? `<span class="badge on">${info.voices} voices</span>` : ""}
        </div>
        <div class="li-prev">${r.preview.slice(0, 2).map(esc).join("<br>") || "(no preview)"}</div>
        <div class="meta">${stats.join(" · ")}</div>
      </div>`;
    li.addEventListener("click", () => {
      lyrSel = i;
      renderLyrResults();
      $("#lyr-use").disabled = false;
    });
    ul.appendChild(li);
  });
}

$("#lyr-search").addEventListener("click", async () => {
  const artist = $("#lyr-artist").value.trim();
  const title = $("#lyr-title").value.trim();
  if (!title) { toast("Title required", true); return; }
  $("#lyr-status").textContent = "Searching…";
  $("#lyr-results").innerHTML = "";
  $("#lyr-use").disabled = true;
  lyrResults = []; lyrSel = -1;
  try {
    const { results } = await api.post("/lyrics/lookup", { artist, title });
    if (!results.length) { $("#lyr-status").textContent = "No timed lyrics found."; return; }
    lyrResults = results
      .map((r) => ({ r, info: timingInfo(r) }))
      .sort((a, b) => b.info.rank - a.info.rank);
    $("#lyr-status").textContent = `${results.length} result(s) — click one, then Use selected`;
    renderLyrResults();
  } catch (e) { $("#lyr-status").textContent = ""; toast(e.message, true); }
});

$("#lyr-use").addEventListener("click", async () => {
  if (lyrSel < 0 || !lyrResults[lyrSel]) return;
  const { r } = lyrResults[lyrSel];
  try {
    await api.post(`/projects/${id}/lyrics`, { provider: r.provider, words: r.words });
    toast("Lyrics saved"); load();
  } catch (e) { toast(e.message, true); }
});
$("#lyr-clear").addEventListener("click", async () => {
  await api.del(`/projects/${id}/lyrics`); load();
});

// ---- theme (karaoke_theme in project.json → exported into the zip) ----

function renderTheme() {
  const kt = project.karaoke_theme || {};
  $("#perf-accent").value = kt.accent || "#ff2b2b";
  document.querySelectorAll("#perf-setup [data-acc], .swatches-inline [data-acc]").forEach((s) => {
    s.classList.toggle("active", s.dataset.acc === $("#perf-accent").value);
  });
  applyAccent();
}

async function saveKaraokeTheme(patchObj) {
  const kt = { ...(project.karaoke_theme || {}), ...patchObj };
  try {
    await api.patch(`/projects/${id}`, { karaoke_theme: kt });
    project.karaoke_theme = kt;
  } catch (e) { toast(e.message, true); }
  renderTheme();
}

function applyAccent() {
  const accent = (project.karaoke_theme || {}).accent || "#ff2b2b";
  const root = document.documentElement;
  root.style.setProperty("--accent", accent);
  root.style.setProperty("--accent-soft", `color-mix(in srgb, ${accent} 14%, transparent)`);
  root.style.setProperty("--glow", `color-mix(in srgb, ${accent} 45%, transparent)`);
  document.querySelectorAll(".swatches-inline [data-acc]").forEach((s) => s.classList.toggle("active", s.dataset.acc === accent));
}

$("#perf-accent").addEventListener("input", (e) => {
  saveKaraokeTheme({ accent: e.target.value });
  applyAccent();
});
document.querySelectorAll(".swatches-inline [data-acc]").forEach((s) => {
  s.addEventListener("click", () => saveKaraokeTheme({ accent: s.dataset.acc }));
});

// ---- auto theme (cover art → accent + speaker colors) ----

function rgbToHsl(r, g, b) {
  const mx = Math.max(r, g, b), mn = Math.min(r, g, b);
  const l = (mx + mn) / 2;
  if (mx === mn) return { h: 0, s: 0, l };
  const d = mx - mn;
  const s = l > 0.5 ? d / (2 - mx - mn) : d / (mx + mn);
  let h;
  if (mx === r) h = (g - b) / d + (g < b ? 6 : 0);
  else if (mx === g) h = (b - r) / d + 2;
  else h = (r - g) / d + 4;
  return { h: h * 60, s, l };
}
function hslToHex(h, s, l) {
  h = (((h % 360) + 360) % 360) / 360;
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;
  const f = (t) => {
    t = (t + 1) % 1;
    if (t < 1 / 6) return p + (q - p) * 6 * t;
    if (t < 1 / 2) return q;
    if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
    return p;
  };
  const to = (x) => Math.round(x * 255).toString(16).padStart(2, "0");
  return `#${to(f(h + 1 / 3))}${to(f(h))}${to(f(h - 1 / 3))}`;
}
function hexToHsl(hex) {
  const n = parseInt(hex.slice(1), 16);
  return rgbToHsl(((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255);
}
function hashHue(str) {
  let h = 0;
  for (const c of String(str)) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return h % 360;
}
function loadImg(url, crossOrigin = false) {
  return new Promise((res, rej) => {
    const img = new Image();
    if (crossOrigin) img.crossOrigin = "anonymous";
    img.onload = () => res(img);
    img.onerror = rej;
    img.src = url;
  });
}

async function extractCoverColor() {
  const urls = [];
  if (project.cover_url) urls.push(fileUrl(project.cover_url));
  const q = [project.artist, project.title].filter(Boolean).join(" ");
  if (q) {
    try {
      const d = await (await fetch(`https://itunes.apple.com/search?term=${encodeURIComponent(q)}&entity=song&limit=1`)).json();
      const url = d.results?.[0]?.artworkUrl100;
      if (url) urls.push(url.replace("100x100bb", "600x600bb"));
    } catch { /* ignore */ }
  }
  let img = null;
  for (let i = 0; i < urls.length && !img; i++) {
    try { img = await loadImg(urls[i], i > 0); } catch { /* try next */ }
  }
  if (!img) return null;
  try {
    const c = document.createElement("canvas");
    c.width = c.height = 64;
    const ctx = c.getContext("2d", { willReadFrequently: true });
    ctx.drawImage(img, 0, 0, 64, 64);
    const px = ctx.getImageData(0, 0, 64, 64).data;
    let r = 0, g = 0, b = 0, n = 0, vr = 0, vg = 0, vb = 0, vn = 0;
    for (let i = 0; i < px.length; i += 4) {
      const R = px[i] / 255, G = px[i + 1] / 255, B = px[i + 2] / 255;
      r += R; g += G; b += B; n++;
      const mx = Math.max(R, G, B), mn = Math.min(R, G, B);
      if (mx > 0.35 && (mx - mn) / mx > 0.35) { vr += R; vg += G; vb += B; vn++; }
    }
    const useV = vn > 80;
    const hsl = rgbToHsl(useV ? vr / vn : r / n, useV ? vg / vn : g / n, useV ? vb / vn : b / n);
    return hslToHex(hsl.h, Math.min(0.85, Math.max(0.6, hsl.s)), 0.55);
  } catch { return null; }
}

let autoThemed = false;
async function autoTheme() {
  const btn = $("#theme-auto");
  btn.disabled = true;
  const old = btn.textContent;
  btn.textContent = "…";
  try {
    let accent = await extractCoverColor();
    if (!accent) accent = hslToHex(hashHue(`${project.artist || ""} ${project.title || project.id}`), 0.72, 0.55);
    const patch = { accent };
    if (lyricSpeakers.length) {
      const speakers = {};
      const base = hexToHsl(accent).h;
      lyricSpeakers.forEach((sp, i) => { speakers[sp] = hslToHex(base + i * 137.5, 0.8, 0.58); });
      patch.speakers = speakers;
    }
    await saveKaraokeTheme(patch);
    renderSpeakerColors();
    autoThemed = true;
    toast("Theme generated");
  } catch (e) { toast(e.message, true); }
  btn.disabled = false;
  btn.textContent = old;
}
$("#theme-auto").addEventListener("click", autoTheme);
function maybeAutoTheme() {
  if (!autoThemed && !(project.karaoke_theme || {}).accent) autoTheme();
}

async function ensureSpeakerTheme() {
  if (!lyricSpeakers.length) return;
  const kt = project.karaoke_theme || {};
  if (!kt.accent) return;
  const saved = kt.speakers || {};
  if (lyricSpeakers.every((sp) => saved[sp])) return;
  const speakers = { ...saved };
  const base = hexToHsl(kt.accent).h;
  lyricSpeakers.forEach((sp, i) => {
    if (!speakers[sp]) speakers[sp] = hslToHex(base + i * 137.5, 0.8, 0.58);
  });
  try {
    await saveKaraokeTheme({ speakers });
    renderSpeakerColors();
  } catch (e) { toast(e.message, true); }
}

// ---- separation quality details ----

const QUALITY_INFO = {
  fast: "MDX23C_D1581.ckpt — lightest model. ≈2 GB VRAM on GPU; CPU works but is slow. Fine for karaoke.",
  balanced: "MDX23C-8KFFT-InstVoc_HQ.ckpt — sharper highs, cleaner vocals. ≈3 GB VRAM.",
  high: "BS-RoFormer ep317 — heavy transformer, best single-model separation. ≈6 GB VRAM.",
  maximum: "BS-RoFormer + MDX23C HQ averaged together — cleanest result, ≈10 GB VRAM, ~2× slower.",
};
function syncQualityInfo() {
  $("#quality-info").textContent = QUALITY_INFO[$("#quality").value] || "";
}
$("#quality").addEventListener("change", syncQualityInfo);
syncQualityInfo();

// CPU-fallback opt-in: only relevant when an NVIDIA GPU is present but
// CUDA is broken — the backend refuses to silently run on CPU otherwise.
const cpuCb = $("#sep-allow-cpu");
if (cpuCb) {
  cpuCb.checked = localStorage.getItem("km-sep-allow-cpu") === "1";
  cpuCb.addEventListener("change", () =>
    localStorage.setItem("km-sep-allow-cpu", cpuCb.checked ? "1" : "0"));
  api.get("/separation/capabilities")
    .then((c) => {
      if (c.nvidia_smi) $("#sep-cpu-row").hidden = false;
      if (c.cuda_available === false) {
        const row = $("#sep-cpu-row");
        row.style.color = "var(--warn, #ff9f1c)";
        row.title = `GPU detected (${c.gpu_name || "?"}) but CUDA unavailable (torch ${c.torch || "?"}${c.torch_cuda ? `+cu${c.torch_cuda}` : ""}) — driver too old or CUDA mismatch`;
      }
    })
    .catch(() => {});
}

load()
  .then(() => { maybeAutoTheme(); ensureSpeakerTheme(); window.__kmHideSplash?.(); })
  .catch((e) => { toast(e.message, true); window.__kmHideSplash?.(); });
