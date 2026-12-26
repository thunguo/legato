import { artworkScript } from "./artwork.ts";
import { componentScript } from "./components.ts";
import { engineScript } from "./engine.ts";
import { examples } from "./examples.ts";
import { labMarkup, labScript, labStyles } from "./lab.ts";
import { plotScript, plotStyles } from "./plots.ts";
import { protocolScript } from "./protocol.ts";
import { boardStyles } from "./styles.ts";

// Bundled sources only. No external assets, network requests or native callbacks.
export function rendererLabPage(theme?: "light" | "dark"): string {
  const data = JSON.stringify(examples).replace(/</g, "\\u003c");
  const script = [protocolScript, artworkScript, componentScript, plotScript, engineScript, labScript].join("\n");
  const policy = "default-src 'none'; script-src 'nonce-legatoLocalBoard'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";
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
