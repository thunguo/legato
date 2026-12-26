// These styles and functions run inside the local board WebView, not the NSH process.
// Arguments are data. Only escaped text, bounded numeric coordinates and known tones
// are inserted in the markup below.
export const plotStyles = String.raw`
.bp-plot{min-width:0;overflow-wrap:anywhere;color:var(--ink);font-variant-numeric:tabular-nums}
.bp-plot>.kicker{margin-bottom:14px}
.bp-plot .bp-muted{color:var(--muted);font-size:12px}
.bp-plot .bp-flow{display:grid;position:relative;margin:6px auto;align-items:center;
  grid-auto-flow:column;grid-auto-columns:minmax(0,1fr);gap:var(--slot)}
.bp-flow.bp-down{grid-auto-flow:row;grid-template-columns:minmax(0,1fr)}
.bp-flow .bp-rank{display:flex;flex-direction:column;align-items:stretch;justify-content:center;
  gap:14px;min-width:0}
.bp-flow.bp-down .bp-rank{flex-direction:row;gap:8px}
.bp-flow .bp-node{position:relative;display:flex;align-items:center;justify-content:center;gap:9px;
  min-width:0;min-height:60px;padding:11px 9px;border-radius:13px;z-index:1;
  background:color-mix(in srgb,var(--tone) 10%,var(--surface))}
.bp-down .bp-node{flex:1;max-width:200px}
.bp-node.bp-current{box-shadow:inset 0 0 0 1.6px var(--tone)}
.bp-node .bp-glyph{color:var(--tone);display:flex;flex-shrink:0}
.bp-node .bp-copy{font-size:13px;font-weight:590;min-width:0;line-height:1.36;text-align:center}
.bp-node .bp-muted{display:block;margin-top:3px;font-weight:400}
.bp-node .bp-state{display:flex;flex-wrap:wrap;justify-content:center;align-items:center;
  gap:3px;font-size:12px;font-weight:500;color:var(--tone);margin-top:4px}
.bp-node.bp-stack{flex-direction:column;gap:4px;padding:9px 5px}
.bp-node.bp-folder{border-top-left-radius:3px}
.bp-node.bp-folder:before{content:"";position:absolute;top:-6px;left:0;width:43%;height:7px;
  background:inherit;clip-path:polygon(0 100%,0 0,85% 0,100% 100%);border-top-left-radius:5px}
.bp-flow .bp-links{position:absolute;inset:0;width:100%;height:100%;color:var(--muted);pointer-events:none}
.bp-flow .bp-tag{position:absolute;transform:translate(-50%,-50%);line-height:16px;
  background:var(--surface);padding:1px 4px;border-radius:4px;font-size:12px;color:var(--muted);
  white-space:nowrap}
.bp-plot .bp-legend{display:grid;gap:5px;padding:0;margin:12px 0 0;font-size:12px;list-style:none}
.bp-plot .bp-vbars{display:flex;align-items:flex-start;justify-content:center;gap:8px;
  padding-top:24px;background:repeating-linear-gradient(0deg,transparent 0 34px,
  color-mix(in srgb,var(--line) 36%,transparent) 34px 35px) 0 24px/100% 105px no-repeat}
.bp-vbars .bp-col{flex:1;min-width:0;max-width:160px;text-align:center}
.bp-vbars .bp-measure{height:105px;position:relative}
.bp-vbars .bp-value{position:absolute;left:0;width:100%;font-size:13px;font-weight:570}
.bp-vbars .bp-muted{margin-top:8px}
.bp-plot .bp-bar{display:block;margin:auto;background:var(--tone);position:absolute;
  width:52%;max-width:64px;left:0;right:0;border-radius:5px 5px 0 0;transform-origin:bottom}
.bp-plot .bp-hrow{font-size:13px;margin-top:11px}
.bp-plot .bp-label{display:flex;flex-wrap:wrap;justify-content:space-between;gap:3px 10px}
.bp-plot .bp-track{display:block;background:var(--soft);height:9px;border-radius:3px;
  position:relative;margin-top:5px}
.bp-track .bp-bar{max-width:none;right:auto;top:0;height:100%;border-radius:3px;transform-origin:left}
.bp-track .bp-zero{position:absolute;height:13px;top:-2px;width:1px;background:var(--muted)}
.bp-plot .bp-line{display:block;width:100%;overflow:visible}
.bp-plot .bp-line text{fill:var(--muted);font-size:12px}
.bp-plot .bp-range{display:flex;gap:6px 12px;justify-content:space-between;flex-wrap:wrap;
  color:var(--muted);font-size:12px}
.bp-plot .bp-range strong{font-weight:580;color:var(--ink)}
.bp-plot .bp-key{display:flex;align-items:center;gap:7px;min-width:0}
.bp-plot .bp-key:before{content:"";width:9px;height:9px;border-radius:50%;background:var(--tone);flex:none}
.bp-plot .bp-round{display:flex;justify-content:center;align-items:center;flex-wrap:wrap;gap:13px}
.bp-round .bp-wheel{display:block;max-width:100%;width:94px}
.bp-round .bp-num{font-size:clamp(24px,3vw,34px);font-weight:620;letter-spacing:-.035em}
.bp-round .bp-legend{flex:1 1 128px;max-width:270px;margin:0}
@media(prefers-reduced-motion:no-preference){
  .bd-animate .bp-flow .bp-node,.bd-animate .bp-round{animation:bp-rise .26s ease-out}
  .bd-animate .bp-links .bp-stroke,.bd-animate .bp-line .bp-stroke{animation:bp-ink .48s ease-out}
  .bd-animate .bp-vbars .bp-bar{animation:bp-up .32s ease-out}
  .bd-animate .bp-track .bp-bar{animation:bp-across .32s ease-out}
}
@keyframes bp-rise{from{opacity:.2}}
@keyframes bp-ink{from{stroke-dasharray:0 1}to{stroke-dasharray:1 1}}
@keyframes bp-up{from{transform:scaleY(0)}}
@keyframes bp-across{from{transform:scaleX(0)}}
`;

export const plotScript = String.raw`
function plotBox(host, title) {
  const box = document.createElement("div");
  box.className = "bp-plot";
  if (title) box.innerHTML = '<div class="kicker">' + esc(title) + '</div>';
  host.append(box);
  return box;
}
function plotMessage(box, text) {
  const p = document.createElement("div");
  p.className = "bp-muted";
  p.textContent = text;
  box.append(p);
}
const plotPalette = ["blue", "purple", "orange", "green", "red"];
function plotTone(tone, index) {
  return "var(--" + (plotPalette.includes(tone) ? tone : plotPalette[index % plotPalette.length]) + ")";
}

function renderGraph(host, data) {
  const box = plotBox(host, data.title);
  const nodes = new Map();
  for (const n of data.nodes || []) {
    if (!n || !n.id || nodes.has(n.id)) return plotMessage(box, "节点标识无效");
    nodes.set(n.id, {n, level:0, inputs:0, next:[]});
  }
  if (!nodes.size) return plotMessage(box, "暂无节点");

  // Stable longest-path layers. Cycles have no such ordering and use the
  // explicit relation list instead, preserving the original direction.
  const edges = [];
  for (const edge of data.edges || []) {
    const a = nodes.get(edge.from), b = nodes.get(edge.to);
    if (!a || !b) return plotMessage(box, "关系引用的节点不存在");
    a.next.push(b);
    b.inputs++;
    edges.push({a, b, label:edge.label || "", dashed:!!edge.dashed});
  }
  const queue = Array.from(nodes.values()).filter(v => !v.inputs);
  for (const v of queue) for (const to of v.next) {
    to.level = Math.max(v.level + 1, to.level);
    if (!--to.inputs) queue.push(to);
  }
  const name = v => v.n.label || v.n.id;
  const describe = e => name(e.a) + (e.dashed ? " ⇢ " : " → ") + name(e.b) + (e.label ? " · " + e.label : "");
  function legend(items) {
    if (!items.length) return;
    const list = document.createElement("ul");
    list.className = "bp-legend";
    for (const item of items) {
      const li = document.createElement("li");
      li.textContent = item;
      list.append(li);
    }
    box.append(list);
  }
  const levels = [];
  for (const v of nodes.values()) (levels[v.level] ||= []).push(v);
  const width = box.clientWidth || host.clientWidth || 1;
  const long = edges.filter(e => e.b.level > e.a.level + 1);
  const labelLen = edges.reduce((w, e) => Math.max(w, String(e.label).length), 0);
  const gap = labelLen ? Math.max(46, Math.min(92, 20 + 12 * labelLen)) : 36;
  const count = levels.length;
  const vertical = data.direction === "down" || width < count * 98 + (count - 1) * gap;
  const slots = Math.max(1, ...levels.map(group => group.length));
  const reserve = long.length ? 14 + long.length * 6 : 0;
  const simple = queue.length !== nodes.size || (vertical && width - reserve < 76 * slots);
  const board = document.createElement("div");
  board.className = "bp-flow" + (vertical || simple ? " bp-down" : "");
  board.style.setProperty("--slot", (simple ? 9 : vertical ? labelLen ? 46 : 30 : gap) + "px");
  if (!vertical && !simple) board.style.maxWidth = (count * 184 + (count - 1) * gap) + "px";
  if (!simple && long.length) {
    if (vertical) board.style.paddingLeft = reserve + "px";
    else board.style.paddingTop = reserve + "px";
  }
  board.setAttribute("role", "group");
  board.setAttribute("aria-label", [data.title || "关系图", ...edges.map(describe)].join("；"));
  box.append(board);

  for (const group of simple ? Array.from(nodes.values(), v => [v]) : levels) {
    const band = document.createElement("div");
    band.className = "bp-rank";
    board.append(band);
    for (const v of group) {
      const n = v.n;
      const narrow = vertical ? (width - reserve) / group.length < 133 : (width - (count-1)*gap) / count < 132;
      const state = ["pending", "running", "done", "failed", "blocked", "skipped"].includes(n.status) ? n.status : "";
      const tone = state === "failed" ? "red" : state === "done" ? "green" :
        state === "running" ? "blue" : state === "blocked" ? "orange" : n.tone;
      const el = document.createElement("div");
      v.el = el;
      el.className = "bp-node" + (narrow ? " bp-stack" : "") +
        (n.shape === "folder" ? " bp-folder" : "") + (state === "running" || n.focus ? " bp-current" : "");
      el.dataset.key = n.id;
      el.style.setProperty("--tone", plotTone(tone, v.level));
      const image = n.icon || (n.shape === "database" || n.shape === "folder" ? n.shape : "");
      const glyph = image ? icon(image, 20) : n.shape === "decision" ? "◇" : "";
      el.innerHTML = (glyph ? '<span class="bp-glyph">' + glyph + '</span>' : "") +
        '<span class="bp-copy">' + esc(name(v)) +
        (n.note ? '<span class="bp-muted">' + esc(n.note) + '</span>' : "") +
        (state ? '<span class="bp-state"><span aria-hidden="true">' + statusIcon(state) + '</span>' +
          esc(statusLabel(state)) + (n.attempt>1 ? ' · 第 '+esc(n.attempt)+' 次' : '') + '</span>' : "") +
        '</span>';
      band.append(el);
    }
  }
  if (simple) return legend(edges.map(describe));
  if (!edges.length) return;

  // Read the actual wrapped node sizes once. All endpoints, including arrow
  // heads, use the same layout coordinate space, unaffected by FLIP transforms.
  for (const v of nodes.values()) {
    const el = v.el;
    const x = el.offsetLeft, y = el.offsetTop, w = el.offsetWidth, h = el.offsetHeight;
    v.start = vertical ? y : x;
    v.end = vertical ? y + h : x + w;
    v.mid = vertical ? x + w/2 : y + h/2;
  }
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "bp-links");
  svg.setAttribute("aria-hidden", "true");
  const xy = (x,y) => vertical ? y + "," + x : x + "," + y;
  let bypass = 0;
  const labels = [];
  svg.innerHTML = edges.map(e => {
    const x = e.a.end + 1, y = e.a.mid, u = e.b.start - 2, z = e.b.mid;
    const m = (x+u)/2;
    let route = "M" + xy(x,y);
    if (e.b.level === e.a.level + 1) {
      route += "C" + xy(m,y) + " " + xy(m,z) + " " + xy(u,z);
      if (e.label) labels.push({e, m, v:(y+z)/2, room:u-x});
    } else {
      const track = 6 + 6 * bypass++;
      route += "L" + [xy(x+9,y), xy(x+9,track), xy(u-9,track), xy(u-9,z), xy(u,z)].join(" ");
    }
    const arrow = "M" + xy(u-5,z-3) + "L" + xy(u,z) + " " + xy(u-5,z+3);
    return '<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5">' +
      '<path d="' + route + '" ' + (e.dashed ? 'stroke-dasharray="4 4"' : 'class="bp-stroke" pathLength="1"') +
      '/><path d="' + arrow + '"/></g>';
  }).join("");
  board.prepend(svg);
  const notes = long.filter(e => e.label);
  const occupied = [];
  for (const {e,m,v,room} of labels) {
    const tag = document.createElement("span");
    tag.className = "bp-tag";
    tag.textContent = e.label;
    const x = vertical ? v : m, y = vertical ? m : v;
    tag.style.left = x + "px";
    tag.style.top = y + "px";
    board.append(tag);
    const w = tag.offsetWidth/2, h = tag.offsetHeight/2;
    if (x < w || x+w > board.clientWidth || (vertical ? h : w) * 2 > room - 10 ||
        occupied.some(t => Math.abs(x-t.x)<w+t.w+3 && Math.abs(y-t.y)<h+t.h+3)) {
      tag.remove();
      notes.push(e);
    } else occupied.push({x,y,w,h});
  }
  legend(notes.map(describe));
}

function renderChart(host, data) {
  const box = plotBox(host, data.title);
  const width = box.clientWidth || host.clientWidth || 1;
  const unit = data.unit || "";
  const fmt = n => String(n) + (unit ? (unit === "%" || unit === "°" ? "" : " ") + unit : "");
  const kind = data.kind;
  const rowData = kind === "ring" && data.value != null ? [{label:data.title, value:data.value}] : data.values;
  if (!Array.isArray(rowData) || !rowData.length) return plotMessage(box, "暂无数据");
  if (rowData.some(x => !x || !Number.isFinite(x.value))) return plotMessage(box, "无效数值");
  const rows = rowData.map((row,i) => ({
    ...row, label:String(row.label || ""), color:plotTone(row.tone, i)
  }));
  const part = document.createElement("div");
  part.setAttribute("role","img");
  part.setAttribute("aria-label", rows.map(r => r.label + " " + fmt(r.value)).join("，"));
  box.append(part);
  const key = (r,i) => ' data-key="' + esc(String(r.id ?? i)) + '" style="--tone:' + r.color + '"';
  const legend = () => '<ul class="bp-legend">' + rows.map((r,i) =>
    '<li class="bp-label"' + key(r,i) + '><span class="bp-key">' +
    esc(r.label) + '</span><strong>' + esc(fmt(r.value)) + '</strong></li>').join("") + '</ul>';
  const values = rows.map(r => r.value);
  const max = Math.max(0, ...values), min = Math.min(0, ...values);
  // Normalise before subtraction so even very large finite values remain finite.
  const scale = Math.max(max,-min) || 1;
  const pos = n => ((n/scale - min/scale) / ((max/scale - min/scale) || 1));

  if (kind === "pie" || kind === "ring") {
    if (min < 0) return plotMessage(part, "占比不能为负");
    const single = kind === "ring" && rows.length === 1;
    const total = single ? (data.max ?? 100) : values.reduce((acc,n) => acc + n/scale, 0);
    if (!Number.isFinite(total) || total <= 0 || (single && max > total))
      return plotMessage(part, total === 0 ? "暂无占比" : "占比超出范围");
    const radius = kind === "pie" ? 24 : 41;
    const stroke = kind === "pie" ? 48 : 13;
    const circumference = 2*Math.PI*radius;
    let offset = 0;
    const starts = rows.map(r => {
      const part = (single ? r.value : r.value/scale) / total;
      const circle = '<circle r="' + radius + '" stroke="' + r.color + '" stroke-dashoffset="' +
        (-offset*circumference) + '" stroke-dasharray="' + part*circumference + ' ' + circumference + '"/>';
      offset += part;
      return circle;
    });
    part.className = "bp-round";
    part.innerHTML = '<svg class="bp-wheel" viewBox="-50 -50 100 100" fill="none" stroke-width="' + stroke +
      '"><g transform="rotate(-90)"><circle r="' + radius + '" stroke="var(--soft)"/>' + starts.join("") +
      '</g></svg>' + (single ? '<strong class="bp-num">' + esc(fmt(max)) + '</strong>' : legend());
    return;
  }

  if (kind === "line") {
    const h = 120, pad = Math.min(8,width/4);
    const points = rows.map((r,i) => [
      rows.length === 1 ? width/2 : pad+(width-2*pad)*i/(rows.length-1),
      h-8-(h-16)*pos(r.value)
    ]);
    const top = Math.max(...values), bottom = Math.min(...values);
    const grid = [0,0.5,1].map(p => '<path stroke="var(--line)" d="M0 '+(h-8-(h-16)*p)+'h'+width+'"/>').join("");
    const line = '<polyline class="bp-stroke" pathLength="1" fill="none" stroke="var(--blue)" stroke-width="2.5" stroke-linejoin="round" points="' +
      points.map(p => p.join(",")).join(" ") + '"/>';
    const peak = values.indexOf(top);
    const marks = points.map(([x,y],i) => '<circle cx="'+x+'" cy="'+y+'" r="'+
      (i===peak?5:Math.min(3.4,width/rows.length/3))+'" stroke="var(--surface)" stroke-width="1.4" fill="var(--blue)"><title>'+
      esc(rows[i].label+" · "+fmt(rows[i].value))+'</title></circle>').join("");
    // Keep endpoint and intermediate labels legible without scaling down the font.
    const stride = Math.max(1, Math.ceil(42*rows.length/width));
    const labels = points.map(([x],i) => {
      const end = i === rows.length-1;
      if (i && (width < 100 || (!end && (i%stride || rows.length-1-i<stride)))) return "";
      const text = Array.from(rows[i].label);
      const edge = Math.max(1,Math.min(7,Math.floor(width/32)));
      const display = text.length>edge ? text.slice(0,edge-1).join("")+"…" : rows[i].label;
      const anchor = rows.length===1 ? "middle" : !i ? "start" : end ? "end" : "middle";
      return '<text x="'+x+'" y="'+(h+15)+'" text-anchor="'+anchor+'">'+esc(display)+'</text>';
    }).join("");
    part.innerHTML = '<div class="bp-range"><span>最低 <strong>'+esc(fmt(bottom))+
      '</strong></span><span>最高 <strong>'+esc(fmt(top))+'</strong></span></div>'+
      '<svg class="bp-line" viewBox="0 0 '+width+' '+(h+20)+'">'+grid+line+marks+labels+'</svg>';
    const ticks = Array.from(part.querySelectorAll("text"), el => ({el, box:el.getBBox()}));
    const last = ticks.pop();
    let limit = -Infinity;
    for (const tick of ticks) {
      const right = tick.box.x + tick.box.width;
      if (tick.box.x < limit || right + 7 > last.box.x) tick.el.remove();
      else limit = right + 7;
    }
    return;
  }

  if (kind !== "bar") return plotMessage(part, "未知图表类型");
  const horizontal = min < 0 || rows.length > 8 || width / rows.length < 82 ||
    rows.some(r => fmt(r.value).length > 10 || r.label.length > 8);
  if (horizontal) {
    const baseline = 100*pos(0);
    part.innerHTML = rows.map((r,i) => {
      const left = Math.min(100*pos(r.value), baseline);
      const extent = Math.abs(100*pos(r.value) - baseline);
      return '<div class="bp-hrow"' + key(r,i) + '><div class="bp-label"><span>' + esc(r.label) +
        '</span><strong>' + esc(fmt(r.value)) + '</strong></div><div class="bp-track">' +
        '<i class="bp-bar" style="left:' + left + '%;width:' + extent + '%"></i>' +
        (min < 0 ? '<i class="bp-zero" style="left:calc('+baseline+'% - 1px)"></i>' : "") + '</div></div>';
    }).join("");
  } else {
    part.className = "bp-vbars";
    part.innerHTML = rows.map((r,i) => {
      const percent = 100*pos(r.value) + "%";
      return '<div class="bp-col"' + key(r,i) + '><div class="bp-measure"><i class="bp-bar" style="height:' +
        percent + ';bottom:0"></i><span class="bp-value" style="bottom:calc(' + percent + ' + 3px)">' +
        esc(fmt(r.value)) + '</span></div><div class="bp-muted">' + esc(r.label) + '</div></div>';
    }).join("");
  }
}
`;
