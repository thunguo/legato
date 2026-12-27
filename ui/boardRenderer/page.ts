import { artworkScript } from "./artwork.ts";
import { componentScript } from "./components.ts";
import { engineScript } from "./engine.ts";
import { examples } from "./examples.ts";
import { labMarkup, labScript, labStyles } from "./lab.ts";
import { plotScript, plotStyles } from "./plots.ts";
import { protocolScript } from "./protocol.ts";
import { boardStyles } from "./styles.ts";

const renderer = [protocolScript, artworkScript, componentScript, plotScript, engineScript].join("\n");
const policy = "default-src 'none'; script-src 'nonce-legatoLocalBoard'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";

// Bundled sources only. No external assets, network requests or native callbacks.
export function rendererLabPage(theme?: "light" | "dark"): string {
  const data = JSON.stringify(examples).replace(/</g, "\\u003c");
  const script = renderer + "\n" + labScript;
  return `<!doctype html>
<html lang="zh-CN" data-theme="${theme === "dark" ? "dark" : "light"}">
<head>
<meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="${policy}">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>白板渲染测试</title>
<style>${boardStyles}${plotStyles}${labStyles}</style>
</head>
<body>
${labMarkup}
<script id="fixtures" type="application/json">${data}</script>
<script nonce="legatoLocalBoard">
"use strict";
(()=>{
${script}
})();
</script>
</body>
</html>`;
}

// Reserve the same space in the host while the page loads.
const inset = 16, skeletonHeight = 165;
export const preparingHeight = skeletonHeight + 2 * inset;

// The live page is constant. Even the first scene crosses the bridge as data.
export const liveBoardPage = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="${policy}">
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>${boardStyles}${plotStyles}
:root,body{background:transparent}
.board{position:relative;padding:${inset}px}
.skeleton{height:${skeletonHeight}px;gap:17px;pointer-events:none}
.skeleton i{
  height:12px;width:25%;border-radius:7px;
  background:linear-gradient(104deg,var(--line) 30%,var(--soft) 50%,var(--line) 70%);
  background-size:320% 100%;animation:sweep 2.25s ease-in-out infinite;
}
.skeleton i:nth-child(2){width:46%;height:30px}
.skeleton i:last-child{width:70%;height:11px}
@keyframes sweep{from{background-position:100% 0}80%,to{background-position:0% 0}}
@container(max-width:420px){
  .skeleton i:first-child{width:40%}
  .skeleton i:nth-child(2){width:65%}
  .skeleton i:last-child{width:86%}
}
main:not(:empty)+.skeleton{position:absolute;inset:${inset}px;height:auto;overflow:hidden}
</style>
</head>
<body>
<div class="board">
  <main></main>
  <div class="bd-panel skeleton" hidden aria-hidden="true"><i></i><i></i><i></i></div>
</div>
<script nonce="legatoLocalBoard">
"use strict";
(()=>{
${renderer}
const send = data => window.nsh.postMessage(JSON.stringify(data));
const mount = document.querySelector('main');
const container = mount.parentElement, skeleton = document.querySelector('.skeleton');
let revision = -1, pending = null;
const board = createBoard(mount, prompt => send({kind:'suggest',revision,prompt}));
new ResizeObserver(()=>{
  if (board.scene || !skeleton.hidden) send({kind:'resize',height:container.offsetHeight});
}).observe(container);
function invalid() {
  skeleton.hidden = true;
  if (!board.scene) send({kind:'resize',height:container.offsetHeight});
  send({kind:'invalid'});
}
function paintPending() {
  const update = pending;
  if (!update) return;
  pending = null;
  try {
    if (board.scene) board.seek(update.scene);
    else {
      board.load(update.scene);
      // Only the first committed scene retires the placeholder, never "ready".
      if (!skeleton.hidden && !document.hidden && !reduced() && skeleton.animate) {
        const fade = skeleton.animate([{opacity:1},{opacity:0}],{duration:180,easing:'ease-out'});
        fade.onfinish = fade.oncancel = () => skeleton.hidden = true;
      } else skeleton.hidden = true;
    }
    revision = update.revision;
    send({kind:'painted',revision});
  } catch { invalid(); }
}
document.addEventListener('visibilitychange',paintPending);
window.addEventListener('message',event=>{
  try {
    const update = JSON.parse(event.data);
    if (!Number.isSafeInteger(update.revision) || update.revision < (pending?.revision ?? revision)) return;
    document.documentElement.dataset.theme = update.dark ? 'dark' : 'light';
    if (update.preparing) {
      if (!board.scene) skeleton.hidden = false;
      return;
    }
    if (update.revision === revision) return;
    // Every update contains a full snapshot. Never defer the first or a hidden WebView's paint.
    const immediate = !board.scene || document.hidden;
    if (!pending && !immediate) requestAnimationFrame(paintPending);
    pending = update;
    if (immediate) paintPending();
  } catch { invalid(); }
});
send({kind:'ready'});
})();
</script>
</body>
</html>`;
