// Opt in with LEGATO_CHROME=/path/to/chrome. No test server or browser driver required.
import test from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { runInNewContext } from "node:vm";
import { liveBoardPage, rendererLabPage } from "../ui/boardRenderer/page.ts";
import { protocolScript } from "../ui/boardRenderer/protocol.ts";
import { examples } from "../ui/boardRenderer/examples.ts";

function verifyRenderer() {
  const $ = id => document.getElementById(id);
  const check = (ok, message) => { if (!ok) throw new Error(message); };
  const click = id => $(id).click();
  const apply = (patch, valid = true) => {
    $("json").value = JSON.stringify(patch);
    click("apply");
    check($("hint").classList.contains("error") !== valid, $("hint").textContent);
    if ($("inspector").hidden) click("source");
  };
  try {
    const examples = JSON.parse($("fixtures").textContent);
    check($("board").getAnimations({subtree:true}).length === 0, "initial content depends on animation");
    for (const [i, example] of examples.entries()) {
      $("cases").children[i].click();
      for (const [step, frame] of example.steps.entries()) {
        if (step) click("next");
        check($("caption").textContent === frame.caption, example.id + " / " + step);
        check($("pageScroll").scrollWidth <= $("pageScroll").clientWidth + 1, "horizontal overflow");
        for (const el of document.querySelectorAll(".piece")) check(el.clientHeight > 0, el.dataset.component);
      }
    }
    $("cases").children[1].click();
    click("next");
    const graph = document.querySelector(".piece-graph");
    click("source");
    click("delta");
    apply({components:{goal:{data:{value:77}}}});
    check(document.querySelector(".piece-graph") === graph, "unchanged graph was replaced");
    click("full");
    check(JSON.parse($("json").value).components.goal.data.value === 77, "patch not merged");
    click("delta");
    check(JSON.parse($("json").value).components.goal.data.value === 77, "lost edited patch");
    apply({layout:{column:[{panel:"goal"},"heading"]}});
    check(!graph.isConnected && document.querySelectorAll(".piece").length === 2, "layout not replaced");
    const goal = document.querySelector(".piece-metric");
    for (const body of ['<script>alert(1)</script>', '<svg onload="alert(1)"></svg>',
      '<img src="x">', '<div style="background:url(x)">x</div>', '<div style="position:fixed">x</div>']) {
      apply({layout:"art",components:{art:{type:"html",data:{body}}}}, false);
      check(document.querySelector(".piece-metric") === goal, "bad artwork replaced last valid scene");
    }
    apply({layout:"art", components:{art:{type:"html",data:{body:'<div style="color:#123456">ok</div>'}}}});
    check(document.querySelector(".piece-html").clientHeight > 0, "local CSS");
    click("restore");
    check(document.querySelector(".piece-graph"), "could not restore example");
    document.body.textContent = "RENDERER_OK";
  } catch (error) {
    document.body.textContent = "RENDERER_FAILED " + error.message;
  }
}

async function verifyPage(t, page, verify) {
  const dir = await mkdtemp(join(tmpdir(), "legato-board-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, "board.html");
  const run = "\n(" + verify.toString().replaceAll("</script>", "<\\/script>") + ")();\n";
  await writeFile(file, page.replace("</body>", '<script nonce="legatoLocalBoard">' + run + '</script></body>'));
  for (const width of [420, 1100]) {
    const { stdout } = await promisify(execFile)(process.env.LEGATO_CHROME, [
      "--headless", "--disable-background-networking", "--disable-sync", "--no-first-run",
      "--disable-extensions", ...(width < 600 ? ["--force-prefers-reduced-motion"] : []),
      "--user-data-dir=" + join(dir, "profile"),
      "--window-size=" + width + ",760", "--dump-dom", pathToFileURL(file).href,
    ], { timeout: 30000 });
    assert.equal(stdout.match(/<body>([^<]*)<\/body>/)?.[1]?.trim(), "RENDERER_OK");
  }
}

const browser = {skip: !process.env.LEGATO_CHROME && "set LEGATO_CHROME to run the browser smoke test"};

test("WebView page renders the examples, edits a live scene and rejects active content", browser,
  t => verifyPage(t, rendererLabPage(), verifyRenderer));

function verifyLive() {
  const check = (ok, message) => { if (!ok) throw new Error(message); };
  const checkBackground = () => {
    for (const node of [document.documentElement, document.body, document.querySelector("main")]) {
      const style = getComputedStyle(node);
      check(style.backgroundImage === "none" && style.backgroundColor === "rgba(0, 0, 0, 0)",
        node.tagName + " obscures the shared whiteboard background");
    }
  };
  const post = (revision, scene, dark = false) =>
    window.dispatchEvent(new MessageEvent("message", {data:JSON.stringify({revision, scene, dark})}));
  try {
    const messages = window.received;
    const callbacks = [];
    window.requestAnimationFrame = cb => callbacks.push(cb);
    const tick = () => callbacks.splice(0).forEach(cb => cb(performance.now()));
    Object.defineProperty(document, "hidden", {value:false,writable:true});
    check(messages[0]?.kind === "ready", "page did not signal readiness");
    checkBackground();
    const skeleton = document.querySelector(".skeleton");
    const prepare = () => window.dispatchEvent(new MessageEvent("message", {
      data:JSON.stringify({preparing:true,revision:0,dark:true})
    }));
    check(skeleton.hidden, "restored scenes must not flash a placeholder");
    prepare();
    const bars = [...skeleton.children];
    check(skeleton.clientHeight > 0 && bars.length === 3 && bars[0].clientWidth < bars[1].clientWidth &&
      bars[1].clientWidth < bars[2].clientWidth, "missing first-frame skeleton");
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    check(getComputedStyle(bars[0]).animationName === (reduced ? "none" : "sweep"), "unexpected motion");
    check(messages.length === 1, "placeholder counted as a paint");
    const frames = JSON.parse(document.getElementById("frames").textContent);
    let revision = 0;
    const art = {type:"html",data:{body:'<svg onload="bad()"></svg>',alt:'<b>示意图</b>'}};
    post(++revision, {layout:"art",components:{art}});
    check(messages.at(-1)?.kind === "painted", "no first paint");
    if (!reduced) {
      const fade = skeleton.getAnimations()[0];
      check(fade?.effect.getTiming().duration === 180, "missing first-frame fade");
      fade.finish();
      fade.onfinish();
    }
    prepare();
    check(skeleton.hidden, "placeholder returned after painting");
    check(document.querySelector(".piece-html").textContent === art.data.alt && !document.querySelector("main b"),
      "first-frame fallback was not plain text");
    post(++revision, {layout:"caption",components:{caption:{type:"html",data:{
      body:'<div style="margin-bottom:10px;padding-left:4px">Title</div><div style="margin-top:10px">Table</div>'
    }}}});
    tick();
    check(messages.at(-1)?.kind === "painted", "individual spacing properties rejected");
    for (const scene of frames) {
      post(++revision, scene);
      tick();
      check(messages.at(-1)?.kind === "painted" && messages.at(-1).revision === revision, "failed frame " + revision);
      check(document.querySelector("main").children.length === 1, "appended instead of reusing scene");
      for (const el of document.querySelectorAll(".piece")) check(el.clientHeight > 0, el.dataset.component);
    }
    const prompt = "只填入输入框 <script>bad()</script>";
    const scene = {layout:{column:["info","ask"]},components:{
      info:{type:"text",data:{title:"new"}},
      ask:{type:"suggestions",data:{items:[{title:"下一步",prompt}]}},
    }};
    post(++revision, scene);
    tick();
    const action = document.querySelector(".suggestion");
    check(action, "missing suggestion");
    const count = messages.length;
    post(++revision, frames[0]);
    scene.components.info.data.title = "changed";
    post(++revision, scene, true);
    post(revision - 1, frames[0]);
    check(messages.length === count, "visible updates did not wait for a single paint");
    tick();
    check(messages.length === count + 1 && messages.at(-1)?.revision === revision, "failed to coalesce updates");
    check(document.querySelector("main").textContent.includes("changed"), "stale snapshot overwrote new scene");
    check(document.documentElement.dataset.theme === "dark", "dark theme");
    checkBackground();
    check(document.querySelector(".suggestion") === action, "unchanged DOM replaced");
    action.click();
    check(messages.at(-1)?.kind === "suggest" && messages.at(-1).revision === revision &&
      messages.at(-1).prompt === prompt, "unexpected action");
    post(++revision, {layout:"art",components:{art}});
    tick();
    check(messages.at(-1)?.kind === "invalid" && action.isConnected, "unsafe update replaced drawing");
    const recovered = {...frames[0], components:{...frames[0].components,art}};
    post(++revision, recovered);
    document.hidden = true;
    document.dispatchEvent(new Event("visibilitychange"));
    check(messages.at(-1)?.kind === "painted" && !action.isConnected, "inactive artwork blocked recovery");
    post(++revision, {...recovered,layout:"art"});
    tick();
    check(messages.at(-1)?.kind === "invalid" && !document.querySelector(".piece-html"), "unsafe artwork revived");
    document.body.textContent = "RENDERER_OK";
  } catch (error) {
    document.body.textContent = "RENDERER_FAILED " + error.message;
  }
}

test("live WebView receives full snapshots, rejects stale scenes and only suggests drafts", browser, t => {
  const snapshotAt = runInNewContext(protocolScript + "\nsnapshotAt");
  const frames = examples.flatMap(x => x.steps.map((_, i) => snapshotAt(x, i)));
  const mock = '<script nonce="legatoLocalBoard">window.received=[];window.nsh={postMessage:s=>received.push(JSON.parse(s))};</script>';
  const data = '<script id="frames" type="application/json">' + JSON.stringify(frames).replaceAll("<", "\\u003c") + '</script>';
  return verifyPage(t, liveBoardPage.replace("<body>", "<body>" + mock + data), verifyLive);
});
