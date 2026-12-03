/* The kit of the applications of a Dolton workspace, version 1.
   The parts that a page uses: <k-app>, <k-board>, <k-table>. A page names its collection
   of records and its fields. The parts draw the records and do the common work: find,
   filter, sort, move a card, open a record, change a field, make and delete a record.
   Each change is written to the workspace, with its writer. The guide: kit/guide.md. */
(() => {
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const list = (s) => String(s ?? "").split(",").map((x) => x.trim()).filter(Boolean);
  /* "name:Name, stage:Stage:state" gives [field, label, kind] for each */
  const spec = (s) => list(s).map((c) => { const [f, label, kind] = c.split(":").map((x) => x.trim()); return [f, label || f, kind || ""]; });
  /* "Lead:,Trial:wait,Won:ok" gives the states in their order, each with its dot */
  const states = (s) => list(s).map((p) => p.split(":").map((x) => x.trim()));
  const money = (n) => (n == null || n === "" || isNaN(n) ? "" : new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumFractionDigits: 0 }).format(n));
  const ago = (at) => {
    const s = (Date.now() - Date.parse(at)) / 1000;
    if (!(s >= 0)) return "";
    return s < 90 ? "now" : s < 5400 ? Math.round(s / 60) + " min" : s < 129600 ? Math.round(s / 3600) + " h" : Math.round(s / 86400) + " d";
  };

  /* ---- the workspace: the records of this application, and who is an agent */
  const api = async (path, method, body) => {
    const r = await fetch(path, { method: method || "GET", headers: body === undefined ? {} : { "content-type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body) });
    const v = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(v.error || "The workspace did not answer.");
    return v;
  };
  let agents = new Set();
  const team = api("api/team/agents").then((v) => { agents = new Set((v.agents || []).map((a) => a.name)); }).catch(() => {});

  const dot = (v, st) => `<span class="k-dot ${esc((st.find((s) => s[0] === v) || [])[1] || "")}"></span>`;
  const state = (v, st) => (v ? `<span class="k-state">${dot(v, st)}${esc(v)}</span>` : "");
  /* a person has a round mark, an agent a square one */
  const who = (name, bare) => (!name ? "" : `<span class="k-who${agents.has(name) ? " agent" : ""}"><i>${esc(String(name)[0].toUpperCase())}</i>${bare ? "" : `<span>${esc(name)}</span>`}</span>`);
  const tags = (v) => list(v).map((t) => `<span class="k-tag">${esc(t)}</span>`).join(" ");
  const changed = (r) => { const by = r._changed_by || r._by, at = r._changed_at || r._at; return by ? `${esc(by)} · ${ago(at)}` : ""; };
  const show = (kind, r, f, st) => kind === "state" ? state(r[f], st) : kind === "who" ? who(r[f]) : kind === "money" ? `<span class="k-num">${money(r[f])}</span>` : kind === "tags" ? tags(r[f]) : kind === "change" ? changed(r) : esc(r[f]);

  /* ---- what a board and a table share: the records, the record that is open */
  class Part extends HTMLElement {
    a(n) { return this.getAttribute(n) || ""; }
    get collection() { return this.a("collection") || this.closest("k-app")?.getAttribute("collection") || "items"; }
    connectedCallback() {
      if (this.rows) return;
      this.rows = []; this.pick = () => true; this.find = () => true; this.open = null; this.fresh = null; this.loaded = false;
      this.st = states(this.a("states")); this.fields = spec(this.a("detail"));
      this.load();
      /* an agent changes records while a person looks: read again, but not under a hand */
      this.timer = setInterval(() => { if (!document.hidden && !this.busy && !this.contains(document.activeElement)) this.load(); }, 4000);
      addEventListener("keydown", (e) => { if (e.key === "Escape" && this.open) this.show(null); });
    }
    disconnectedCallback() { clearInterval(this.timer); }
    async load() {
      try {
        await team;
        const v = await api("api/records/" + encodeURIComponent(this.collection));
        const rows = Object.entries(v.records || {}).map(([id, r]) => ({ ...(r && typeof r === "object" ? r : { value: r }), id }));
        const same = this.loaded && JSON.stringify(rows) === JSON.stringify(this.rows);
        this.rows = rows; this.loaded = true; this.failed = "";
        if (!same) this.draw();
      } catch (e) { this.failed = e.message; this.draw(); }
    }
    shown() { return this.rows.filter((r) => this.pick(r) && this.find(r)); }
    row(id) { return this.fresh && this.fresh.id === id ? this.fresh : this.rows.find((r) => r.id === id); }
    async save(r) {
      const { id, ...value } = r;
      if (this.fresh === r) { this.rows.push(r); this.fresh = null; }
      this.draw();
      try { await api(`api/records/${encodeURIComponent(this.collection)}/${encodeURIComponent(id)}`, "PUT", value); } catch (e) { this.failed = e.message; }
      await this.load();
    }
    async remove(r) {
      this.open = null;
      if (this.fresh === r) { this.fresh = null; return this.draw(); }
      this.rows = this.rows.filter((x) => x !== r); this.draw();
      try { await api(`api/records/${encodeURIComponent(this.collection)}/${encodeURIComponent(r.id)}`, "DELETE"); } catch (e) { this.failed = e.message; }
      await this.load();
    }
    /* a new record is written at its first change: an empty one is not kept */
    make(start) { this.fresh = { id: "r" + Date.now().toString(36) + Math.random().toString(36).slice(2, 5), ...start }; this.show(this.fresh.id, true); }
    show(id, focus) {
      this.open = id; if (!id) this.fresh = null;
      this.draw();
      if (focus) this.querySelector(".k-detail [contenteditable]")?.focus();
    }
    draw() {
      const app = this.closest("k-app");
      if (!this.loaded && !this.failed) return;
      this.innerHTML = this.rows.length || this.fresh ? this.body() + this.detail() : "";
      app?.frame(this);
      this.wire();
      const d = this.querySelector(".k-detail"); if (!d) return;
      const r = this.row(this.open);
      /* a person who went on to the next field stays in it after the page drew again */
      if (this.next) { const to = d.querySelector(`[data-f="${CSS.escape(this.next)}"]`); this.next = ""; setTimeout(() => to?.focus()); }
      d.querySelector("[data-close]").onclick = () => this.show(null);
      d.querySelector("[data-delete]").onclick = () => { if (this.fresh === r || confirm("Delete this record?")) this.remove(r); };
      d.querySelectorAll("[data-f]").forEach((el) => {
        const f = el.dataset.f, kind = el.dataset.kind;
        const set = (v) => { if (String(r[f] ?? "") === String(v ?? "")) return; r[f] = v; this.save(r); };
        if (el.matches("select")) el.onchange = () => set(el.value);
        else if (el.matches("textarea")) el.onblur = (e) => { this.next = e.relatedTarget?.dataset?.f || ""; set(el.value.trim()); };
        else {
          el.onkeydown = (e) => { if (e.key === "Enter") { e.preventDefault(); el.blur(); } };
          /* a field with a mark or a format shows its plain value while a person changes it */
          el.onfocus = () => { if (kind) el.textContent = r[f] ?? ""; };
          el.onblur = (e) => { this.next = e.relatedTarget?.dataset?.f || ""; const t = el.textContent.trim(); set(kind === "money" ? (t === "" ? "" : Number(t.replace(/[^0-9.-]/g, "")) || 0) : t); if (kind) this.draw(); };
        }
      });
      if (!r || this.fresh === r) return;
      api(`api/history/${encodeURIComponent(this.collection)}/${encodeURIComponent(r.id)}`).then((v) => {
        const at = this.querySelector(".k-history"); if (!at || this.open !== r.id) return;
        at.innerHTML = (v.changes || []).slice(-8).reverse().map((c) => `<li>${who(c.by, true)}<span><b>${esc(c.by)}</b> ${esc(c.what || (c.op === "delete" ? "deleted this record" : c.version === 1 ? "made this record" : "changed this record"))}</span><time>${ago(new Date(c.at).toISOString())}</time></li>`).join("");
        at.previousElementSibling.hidden = !at.innerHTML;
      }).catch(() => {});
    }
    detail() {
      const r = this.row(this.open); if (!r) return "";
      const title = this.fields[0];
      const field = ([f, label, kind]) => {
        /* each state, and the value of the record also when no state has its name */
        if (kind === "state") return `<select class="k-select" data-f="${esc(f)}">${[...new Set([r[f] ?? "", ...this.st.map((s) => s[0])])].map((v) => `<option${v === (r[f] ?? "") ? " selected" : ""}>${esc(v)}</option>`).join("")}</select>`;
        if (kind === "change") return `<span class="k-soft">${changed(r)}</span>`;
        const text = kind === "money" ? money(r[f]) : kind === "who" ? who(r[f]) : kind === "tags" ? tags(r[f]) : esc(r[f]);
        return text;
      };
      const rows = this.fields.filter(([, , kind]) => kind !== "text").map((s) => { const [f, label, kind] = s; const fixed = kind === "state" || kind === "change";
        return `<dt>${esc(label)}</dt><dd${fixed ? "" : ` contenteditable data-f="${esc(f)}" data-kind="${esc(kind)}" data-label="${esc(label)}"`}>${field(s)}</dd>`; }).join("");
      const long = this.fields.filter(([, , kind]) => kind === "text").map(([f, label]) => `<div class="k-section">${esc(label)}</div><textarea class="k-area" data-f="${esc(f)}" placeholder="${esc(label)}">${esc(r[f])}</textarea>`).join("");
      return `<aside class="k-detail"><div class="k-detail-head"><h2>${esc(title ? r[title[0]] : "") || "New"}</h2><span class="k-sp"></span><button class="k-btn quiet" data-close>Close</button></div>
        <div class="k-detail-body k-scroll"><dl class="k-fields">${rows}</dl>${long}
        <div class="k-section" hidden>Changes</div><ul class="k-history"></ul>
        <div class="k-detail-foot"><button class="k-btn quiet" data-delete>Delete</button></div></div></aside>`;
    }
  }

  /* <k-app title="Deals" new="New deal" filter="segment" collection="deals"> : the head,
     the filters and the body around one part */
  customElements.define("k-app", class extends HTMLElement {
    connectedCallback() {
      if (this.head) return;
      /* a script that runs before the page is read waits for the part inside */
      if (!this.firstElementChild && document.readyState === "loading") return addEventListener("DOMContentLoaded", () => this.connectedCallback(), { once: true });
      /* (not "part": an element has a property of that name already) */
      this.view = this.firstElementChild;
      this.head = document.createElement("div"); this.head.className = "k-head";
      this.head.innerHTML = `<h1>${esc(this.getAttribute("title"))}</h1><span class="k-count"></span><span class="k-sp"></span><input class="k-input" placeholder="Find" style="width:200px" hidden><button class="k-btn main" hidden>${esc(this.getAttribute("new") || "New")}</button>`;
      this.bar = document.createElement("div"); this.bar.className = "k-filters"; this.bar.hidden = true;
      this.said = document.createElement("div"); this.said.className = "k-said"; this.said.hidden = true;
      this.body = document.createElement("div"); this.body.className = "k-body";
      /* inside the page of a workspace the name is above the frame already */
      if (window.self !== window.top) this.classList.add("framed");
      this.prepend(this.head, this.bar, this.said); this.append(this.body); if (this.view) this.body.append(this.view);
      /* (and the filters take the place of the name) */
      if (this.classList.contains("framed")) this.head.prepend(this.bar);
      this.empty = document.createElement("div"); this.empty.className = "k-empty";
      this.empty.innerHTML = `<h2>No ${esc((this.getAttribute("title") || "records").toLowerCase())} yet</h2><button class="k-btn main">${esc(this.getAttribute("new") || "New")}</button>`;
      this.body.append(this.empty); this.empty.hidden = true;
      const make = () => this.view?.make(this.view.start ? this.view.start() : {});
      this.head.querySelector("button").onclick = make; this.empty.querySelector("button").onclick = make;
      this.head.querySelector("input").oninput = (e) => { const q = e.target.value.toLowerCase(); this.view.find = (r) => !q || JSON.stringify(r).toLowerCase().includes(q); this.view.draw(); };
      this.value = "";
      this.bar.onclick = (e) => { const b = e.target.closest(".k-chip"); if (!b) return; this.value = b.dataset.v; const by = this.getAttribute("filter"); this.view.pick = (r) => !this.value || list(r[by]).includes(this.value); this.view.draw(); };
    }
    /* the part calls this after each draw */
    frame(part) {
      const rows = part.rows, by = this.getAttribute("filter"), none = !rows.length && !part.fresh;
      this.head.querySelector(".k-count").textContent = rows.length || "";
      this.head.querySelector("input").hidden = none; this.head.querySelector("button").hidden = none;
      this.empty.hidden = !none; part.hidden = none;
      this.said.hidden = !part.failed; this.said.textContent = part.failed || "";
      const values = by ? [...new Set(rows.flatMap((r) => list(r[by])))].sort() : [];
      this.bar.hidden = !values.length;
      this.bar.innerHTML = [["", "All", rows.length], ...values.map((v) => [v, v, rows.filter((r) => list(r[by]).includes(v)).length])]
        .map(([v, label, n]) => `<button class="k-chip" data-v="${esc(v)}" aria-pressed="${v === this.value}">${esc(label)} <span class="k-count">${n}</span></button>`).join("");
    }
  });

  /* <k-board group="stage" groups="Lead,Talking,Trial,Won" card-title="name" card-text="note"
       card-who="owner" card-tags="segment" card-value="value" states="Won:ok" detail="…"> */
  customElements.define("k-board", class extends Part {
    start() { return { [this.a("group")]: list(this.a("groups"))[0] }; }
    /* the states of a board are its columns, in their order; `states` gives the dots */
    connectedCallback() { const d = Object.fromEntries(states(this.a("states"))); this.setAttribute("states", list(this.a("groups")).map((g) => g + ":" + (d[g] || "")).join(",")); super.connectedCallback(); }
    body() {
      const g = this.a("group"), cols = list(this.a("groups")), value = this.a("card-value");
      return `<div class="k-cols">` + cols.map((col, i) => {
        /* a record with a value that no column has is shown in the first column */
        const rows = this.shown().filter((r) => r[g] === col || (i === 0 && !cols.includes(r[g])));
        const sum = value ? rows.reduce((t, r) => t + (Number(r[value]) || 0), 0) : 0;
        return `<section class="k-col" data-col="${esc(col)}"><div class="k-col-head">${state(col, this.st)}<span class="k-count">${rows.length || ""}</span><span class="k-sum">${sum ? money(sum) : ""}</span></div>
          <div class="k-col-body k-scroll">${rows.map((r) => `<article class="k-card" draggable="true" data-id="${esc(r.id)}"><h3>${esc(r[this.a("card-title")])}</h3>${r[this.a("card-text")] ? `<p>${esc(r[this.a("card-text")])}</p>` : ""}
            <div class="k-card-foot">${who(r[this.a("card-who")])}${tags(r[this.a("card-tags")])}${value ? `<span class="k-num">${money(r[value])}</span>` : ""}</div></article>`).join("")}</div></section>`;
      }).join("") + `</div>`;
    }
    wire() {
      this.querySelectorAll(".k-card").forEach((c) => {
        c.onclick = () => this.show(c.dataset.id);
        c.ondragstart = (e) => { this.busy = true; e.dataTransfer.setData("text/plain", c.dataset.id); c.classList.add("drag"); };
        c.ondragend = () => { this.busy = false; c.classList.remove("drag"); };
      });
      this.querySelectorAll(".k-col").forEach((col) => {
        col.ondragover = (e) => { e.preventDefault(); col.classList.add("over"); };
        col.ondragleave = () => col.classList.remove("over");
        col.ondrop = (e) => { e.preventDefault(); this.busy = false; const r = this.row(e.dataTransfer.getData("text/plain")); if (r && r[this.a("group")] !== col.dataset.col) { r[this.a("group")] = col.dataset.col; this.save(r); } else this.draw(); };
      });
    }
  });

  /* <k-table columns="name:Name, stage:Stage:state, value:Value:money, _changed:Changed:change"
       detail="name:Name, …" states="Open:,Done:ok"> : a row opens its record beside the table */
  customElements.define("k-table", class extends Part {
    start() { return {}; }
    body() {
      this.cols = spec(this.a("columns"));
      let rows = this.shown();
      const f = this.sort, key = (r) => (f === "_changed" ? Date.parse(r._changed_at || r._at) || 0 : r[f] ?? "");
      if (f) rows = [...rows].sort((x, y) => (key(x) > key(y) ? 1 : key(x) < key(y) ? -1 : 0) * (this.down ? -1 : 1));
      const right = (kind) => (kind === "money" ? " class='r'" : "");
      return `<div class="k-table-wrap k-scroll"><table class="k-table"><thead><tr>${this.cols.map(([c, label, kind]) => `<th data-f="${esc(c)}"${right(kind)}${f === c ? ` aria-sort="${this.down ? "descending" : "ascending"}"` : ""}>${esc(label)}</th>`).join("")}</tr></thead>
        <tbody>${rows.map((r) => `<tr data-id="${esc(r.id)}" aria-selected="${r.id === this.open}">${this.cols.map(([c, , kind]) => `<td${right(kind)}>${show(kind, r, c, this.st)}</td>`).join("")}</tr>`).join("")}</tbody></table></div>`;
    }
    wire() {
      this.querySelectorAll("th").forEach((th) => th.onclick = () => { this.down = this.sort === th.dataset.f && !this.down; this.sort = th.dataset.f; this.draw(); });
      this.querySelectorAll("tbody tr").forEach((tr) => tr.onclick = () => this.show(tr.dataset.id));
    }
  });
})();
