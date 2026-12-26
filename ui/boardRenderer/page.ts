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

// The live page is constant. Even the first scene crosses the bridge as data.
export const liveBoardPage = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="${policy}">
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>${boardStyles}${plotStyles}
body{background:linear-gradient(145deg,var(--north),var(--back) 50%,var(--south))}
.board{padding:16px}
</style>
</head>
<body>
<main class="board"></main>
<script nonce="legatoLocalBoard">
"use strict";
(()=>{
${renderer}
const send = data => window.nsh.postMessage(JSON.stringify(data));
const mount = document.querySelector('main');
let revision = -1, pending = null;
const board = createBoard(mount, prompt => send({kind:'suggest',revision,prompt}));
new ResizeObserver(()=>send({kind:'resize',height:mount.offsetHeight})).observe(mount);
function paintPending() {
  const update = pending;
  if (!update) return;
  pending = null;
  try {
    if (board.scene) board.seek(update.scene);
    else board.load(update.scene);
    revision = update.revision;
    send({kind:'painted',revision});
  } catch {
    send({kind:'invalid'});
  }
}
document.addEventListener('visibilitychange',paintPending);
window.addEventListener('message',event=>{
  try {
    const update = JSON.parse(event.data);
    if (!Number.isSafeInteger(update.revision) || update.revision < (pending?.revision ?? revision)) return;
    document.documentElement.dataset.theme = update.dark ? 'dark' : 'light';
    if (update.revision === revision) return;
    // Every update contains a full snapshot. Never defer the first or a hidden WebView's paint.
    const immediate = !board.scene || document.hidden;
    if (!pending && !immediate) requestAnimationFrame(paintPending);
    pending = update;
    if (immediate) paintPending();
  } catch {
    send({kind:'invalid'});
  }
});
send({kind:'ready'});
})();
</script>
</body>
</html>`;
