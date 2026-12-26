const light = {north:"#e2edff", back:"#f7f8fc", south:"#f6e7ec"};
const dark = {north:"#202d48", back:"#141820", south:"#352630"};

// A single gradient stays behind all rounds as the board scrolls.
export function boardBackground(isDark: boolean) {
  const {north, back, south} = isDark ? dark : light;
  return `linear-gradient(145deg, ${north}, ${back} 50%, ${south})`;
}

export const boardStyles = String.raw`
:root{
  color-scheme:light;--ink:#191d28;--muted:#626b7a;--surface:#fff;--soft:#f2f5fa;--line:#dfe4ee;
  --blue:#2c59cc;--red:#bb344b;--green:#12805c;--orange:#af651f;--purple:#7948c5;
  --back:${light.back};--north:${light.north};--south:${light.south};--shadow:0 6px 18px -7px #384e7620,0 2px 5px #293a5d08;
  font:400 14px/1.5 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",system-ui,sans-serif;
  color:var(--ink);background:var(--surface);font-variant-numeric:tabular-nums;
}
:root[data-theme=dark]{
  color-scheme:dark;--ink:#f2f4fa;--muted:#afb7c9;--surface:#222731;--soft:#2d3340;--line:#3b4353;
  --blue:#93b6ff;--red:#ff97a1;--green:#6fddaf;--orange:#ffbb80;--purple:#c7a8ff;
  --back:${dark.back};--north:${dark.north};--south:${dark.south};--shadow:0 5px 16px #090c182d;
}
*{box-sizing:border-box}
body,h1,h2,h3,p{margin:0}
button,input,select,textarea{font:inherit;color:inherit}
button{display:inline-flex;align-items:center;justify-content:center;gap:6px;cursor:pointer;border:0;background:none;border-radius:9px;min-height:32px;padding:5px 10px;font-size:13px;line-height:1.4}
button:disabled{opacity:.35;cursor:default}
button:enabled:hover{background:var(--soft)}
:focus-visible{outline:2px solid var(--blue);outline-offset:2px}
[hidden]{display:none!important}
button svg,.piece svg[aria-hidden=true]{flex:none}
strong{font-weight:600}
.board{--gap:14px;min-width:0;overflow-wrap:anywhere;text-align:left;container-type:inline-size}
.board *{min-width:0}
.bd-panel,.bd-column{display:flex;flex-direction:column;gap:var(--gap)}
.bd-panel{border-radius:19px;background:var(--surface);box-shadow:var(--shadow);padding:clamp(15px,3.2cqw,25px);justify-content:center}
.bd-panel .bd-panel{background:var(--soft);box-shadow:none;border-radius:13px}
.bd-panel .bd-column{gap:13px}
.bd-panel:has(.bd-text.hero){padding-block:clamp(28px,6cqw,58px)}
.bd-panel:has(>.piece-callout){background:color-mix(in srgb,var(--hint,var(--orange)) 9%,var(--surface))}
.bd-panel:has(>.piece-callout .error){--hint:var(--red)}
.bd-panel:has(>.piece-callout .success){--hint:var(--green)}
.bd-panel:has(>.piece-callout .info){--hint:var(--blue)}
.bd-row>.bd-column>.bd-panel:not(:has(>.piece-callout)){flex:1}
.bd-group{container-type:inline-size}
.bd-row{display:grid;gap:var(--gap);grid-template-columns:var(--columns);align-items:stretch}
@container(max-width:700px){.bd-row.many{grid-template-columns:repeat(2,minmax(0,1fr))}}
@container(max-width:610px){
  .bd-row{grid-template-columns:1fr}
  .bd-row.lead{grid-template-columns:1fr 1fr}
  .bd-row.lead>:first-child{grid-column:1/-1}
}
@container(max-width:390px){.bd-row.lead,.bd-row.many{grid-template-columns:minmax(0,1fr)}}
.piece{container-type:inline-size}
.kicker,.bd-detail{font-size:13px;line-height:1.5;color:var(--muted)}
.kicker{font-weight:550}
.bd-detail{margin-top:5px}
.bd-text h2{font-weight:640;line-height:1.32;font-size:clamp(20px,3.5cqw,28px);letter-spacing:-.02em}
.bd-text .kicker+h2{margin-top:5px}
.bd-text.hero{text-align:center}
.bd-text.hero h2{font-size:clamp(22px,4.3cqw,32px);margin:9px 0}
.bd-text.body h2{font-size:16px;margin-bottom:5px}
.bd-text.caption,.bd-text.caption h2{text-align:center;font-size:13px;color:var(--muted)}
.bd-text>div{white-space:pre-wrap}
.bd-topics{display:flex;gap:8px;flex-wrap:wrap}
.topic{display:flex;align-items:center;gap:7px;background:var(--soft);font-size:13px;font-weight:540;padding:6px 12px;border-radius:30px}
.topic.focus{background:color-mix(in srgb,var(--blue) 9%,var(--surface));box-shadow:inset 0 0 0 1.5px var(--blue)}
.topic-glyph{display:none}
.bd-topics.expanded,.bd-panel:has(.hero) .bd-topics.auto{gap:12px;justify-content:center;max-width:660px;margin:4px auto 0}
:is(.bd-topics.expanded,.bd-panel:has(.hero) .bd-topics.auto) .topic{
  position:relative;flex:1 1 100px;max-width:220px;flex-direction:column;justify-content:center;
  padding:32px 8px 20px;gap:12px;border-radius:16px;font-size:14px;text-align:center;min-height:130px;
}
:is(.bd-topics.expanded,.bd-panel:has(.hero) .bd-topics.auto) .topic .topic-glyph{display:inline-flex}
:is(.bd-topics.expanded,.bd-panel:has(.hero) .bd-topics.auto) .topic .state{position:absolute;top:12px;right:12px}
@container(max-width:340px){
  .bd-topics.expanded{gap:6px}
  .bd-topics.expanded .topic{flex-basis:27%;font-size:12px;padding-inline:4px}
  .topic-glyph svg{width:32px;height:32px}
}
.state{display:inline-grid;place-items:center;width:16px;height:16px;border-radius:50%;border:1.6px solid var(--line);flex:none;color:var(--muted)}
.state svg{stroke-width:2.6}
.state-running{border-color:color-mix(in srgb,var(--blue) 40%,transparent);color:var(--blue)}
.state-running:before{content:'';width:6px;height:6px;border-radius:100%;background:currentColor}
.state-skipped:before{content:'';width:7px;border-top:1.5px solid}
.state-done{border-color:var(--green);color:var(--green)}
.state-failed{border-color:var(--red);color:var(--red)}
.state-blocked{border-color:var(--orange);color:var(--orange)}
.bd-value{font-size:clamp(26px,17cqw,44px);line-height:1.18;letter-spacing:-.03em;margin:10px 0 6px;font-weight:620}
.bd-value small{margin-left:6px;font-size:.5em;letter-spacing:0}
.change{font-size:14px;font-weight:600}
.positive{color:var(--green)}.negative{color:var(--red)}
.checks{display:grid;gap:12px}
.kicker+.checks{margin-top:14px}
.check{display:flex;align-items:flex-start;gap:9px}
.check .state{margin-top:3px}
.check .bd-detail{margin-top:2px;font-size:12px}
.attempt{margin-left:6px;color:var(--muted);font-size:12px}
.bd-progress{display:flex;justify-content:space-between;align-items:center;flex-wrap:wrap;gap:8px;font-size:13px}
.track{height:7px;overflow:hidden;border-radius:8px;margin-top:10px;background:var(--soft)}
.track i{display:block;height:100%;background:var(--green);border-radius:inherit}
.track .unknown{width:30%;background:var(--blue);animation:waiting 1.8s infinite alternate ease-in-out}
@keyframes waiting{to{transform:translateX(233%)}}
.notice strong{display:flex;align-items:center;gap:6px;margin-bottom:6px;color:var(--orange);font-size:13px}
.notice.info strong{color:var(--blue)}.notice.success strong{color:var(--green)}.notice.error strong{color:var(--red)}
.suggestions{display:flex;gap:10px;flex-wrap:wrap}
.suggestion{flex:1 1 180px;background:var(--surface);text-align:left;justify-content:flex-start;padding:12px 14px;gap:10px;box-shadow:var(--shadow);border-radius:14px}
.suggestion>span{flex:1}.suggestion .bd-detail{margin-top:2px;font-size:12px}
.suggestion svg:first-child{color:var(--blue)}.suggestion svg:last-child{color:var(--muted)}
@media(prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}

`;
