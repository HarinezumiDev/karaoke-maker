const $ = (sel) => document.querySelector(sel);

const api = {
  async get(path) {
    const r = await fetch(`/api${path}`);
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
    return r.json();
  },
  async post(path, body) {
    const r = await fetch(`/api${path}`, {
      method: "POST",
      body: JSON.stringify(body),
      headers: { "Content-Type": "application/json" },
    });
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || r.statusText);
    return r.json();
  },
};

function toast(msg, isError = false) {
  let el = $(".toast");
  if (!el) {
    el = document.createElement("div");
    el.className = "toast";
    document.body.appendChild(el);
  }
  el.textContent = msg;
  el.classList.toggle("error", isError);
  el.classList.add("show");
  clearTimeout(el._t);
  el._t = setTimeout(() => el.classList.remove("show"), 4000);
}

function fmtDuration(ms) {
  if (!ms) return "";
  const s = Math.round(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

async function refreshProjects() {
  const { projects } = await api.get("/projects");
  const ul = $("#projects");
  ul.innerHTML = "";
  if (!projects.length) {
    ul.innerHTML = `<li class="meta">No projects yet</li>`;
    return;
  }
  for (const p of projects) {
    const li = document.createElement("li");
    li.innerHTML = `
      <a class="status-dot" href="/project?id=${p.id}" title="open"></a>
      <a class="title link" href="/project?id=${p.id}">${escapeHtml(p.title || p.id)}</a>
      <span class="meta">${escapeHtml(p.artist)} ${fmtDuration(p.duration_ms)}</span>
      ${p.has_stems ? `<span class="badge on">stems</span>` : ""}
      ${p.has_lyrics ? `<span class="badge on">lyrics</span>` : ""}
      <button class="ghost" data-del="${p.id}" title="delete"><svg viewBox="0 0 24 24"><path d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"/></svg></button>`;
    ul.appendChild(li);
  }
  ul.querySelectorAll("[data-del]").forEach((b) =>
    b.addEventListener("click", async () => {
      if (!confirm("Delete project?")) return;
      await fetch(`/api/projects/${b.dataset.del}`, { method: "DELETE" });
      refreshProjects();
    })
  );
}

// --- ingest ---

// --- ingest progress (inline, next to the inputs) ---

const ip = {
  el: $("#ingest-prog"),
  label: $("#ip-label"),
  pct: $("#ip-pct"),
  bar: $("#ip-bar"),
};
function showIngest(label) {
  ip.el.hidden = false;
  ip.label.textContent = label || "working…";
  ip.pct.textContent = "";
  ip.bar.style.width = "0%";
}
function setIngest(frac, label) {
  if (label) ip.label.textContent = label;
  ip.bar.style.width = `${Math.round(Math.min(1, Math.max(0, frac)) * 100)}%`;
  ip.pct.textContent = `${Math.round(frac * 100)}%`;
}
function hideIngest() { ip.el.hidden = true; }

async function uploadFile(file) {
  showIngest(`uploading ${file.name}`);
  const fd = new FormData();
  fd.append("file", file);
  try {
    const { project, job_id } = await new Promise((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      xhr.open("POST", "/api/projects/upload");
      xhr.upload.onprogress = (e) => {
        if (e.lengthComputable) setIngest(e.loaded / e.total * 0.9, `uploading ${file.name}`);
      };
      xhr.onload = () => {
        try {
          const d = JSON.parse(xhr.responseText);
          if (xhr.status >= 200 && xhr.status < 300) resolve(d);
          else reject(new Error(d.error || xhr.statusText));
        } catch { reject(new Error(xhr.statusText)); }
      };
      xhr.onerror = () => reject(new Error("network error"));
      xhr.send(fd);
    });
    setIngest(0.95, "processing audio");
    watchIngestJob(job_id, project.id);
    refreshProjects();
  } catch (e) {
    hideIngest();
    toast(e.message, true);
  }
}

// Watch an ingest job and reflect it in the inline progress.
function watchIngestJob(jobId, projectId) {
  const finish = (type, payload) => {
    if (type === "done") {
      hideIngest();
      refreshProjects();
      if (projectId) location.href = `/project?id=${projectId}`;
    } else {
      ip.label.textContent = `ingest failed: ${payload}`;
      ip.bar.style.width = "0%";
      ip.pct.textContent = "!";
      toast(`Ingest failed: ${payload}`, true);
      refreshProjects();
    }
  };
  // Sync current state first — the job may have finished before we subscribed.
  api.get(`/jobs/${jobId}`).then(({ job }) => {
    if (job.status === "done") finish("done");
    else if (job.status === "error") finish("error", job.error);
    else if (job.progress > 0) setIngest(job.progress, job.stage);
  }).catch(() => {});
  const es = new EventSource(`/api/jobs/events?job_id=${jobId}`);
  es.addEventListener("job", (ev0) => {
    const ev = JSON.parse(ev0.data);
    if (ev.update.type === "progress") {
      const stage = ev.update.stage || "";
      setIngest(ev.update.progress, stage || ip.label.textContent);
    } else if (ev.update.type === "done") {
      es.close();
      finish("done");
    } else if (ev.update.type === "error") {
      es.close();
      finish("error", ev.update.error);
    }
  });
  es.onerror = () => es.close();
}

const dz = $("#dropzone");
const fi = $("#file-input");
dz.addEventListener("click", () => fi.click());
fi.addEventListener("change", () => fi.files[0] && uploadFile(fi.files[0]));
["dragover", "dragleave", "drop"].forEach((ev) =>
  dz.addEventListener(ev, (e) => {
    e.preventDefault();
    dz.classList.toggle("drag", ev === "dragover");
    if (ev === "drop" && e.dataTransfer.files[0]) uploadFile(e.dataTransfer.files[0]);
  })
);

let pendingYt = null; // {url, meta}

$("#yt-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const url = $("#yt-url").value.trim();
  if (!url) return;
  const btn = $("#yt-btn");
  btn.disabled = true;
  showIngest("fetching video info");
  $("#yt-preview").hidden = true;
  try {
    const r = await api.post("/resolve-url", { url });
    hideIngest();
    pendingYt = { url, meta: r.meta };
    $("#yp-title").textContent = r.title || r.uploader || "Untitled";
    $("#yp-artist").textContent = r.artist || "";
    $("#yp-dur").textContent = fmtDuration(r.duration_ms || 0);
    const thumb = $("#yp-thumb");
    thumb.hidden = true;
    thumb.onerror = () => { thumb.hidden = true; };
    if (r.thumbnail) thumb.src = r.thumbnail;
    $("#yt-preview").hidden = false;
    btn.disabled = false;
  } catch (err) {
    hideIngest();
    toast(err.message, true);
    btn.disabled = false;
  }
});

$("#yp-cancel").addEventListener("click", () => {
  pendingYt = null;
  $("#yt-preview").hidden = true;
});

$("#yp-confirm").addEventListener("click", async () => {
  if (!pendingYt) return;
  const { url, meta } = pendingYt;
  pendingYt = null;
  $("#yt-preview").hidden = true;
  showIngest("creating project");
  try {
    const { project, job_id } = await api.post("/projects/from-url", { url, meta });
    ip.label.textContent = project.title ? `fetching ${project.title}` : "fetching…";
    watchIngestJob(job_id, project.id);
    $("#yt-url").value = "";
    refreshProjects();
  } catch (err) {
    hideIngest();
    toast(err.message, true);
  }
});

refreshProjects().finally(() => window.__kmHideSplash?.());
