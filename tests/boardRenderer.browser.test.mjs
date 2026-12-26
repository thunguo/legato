// Opt in with LEGATO_CHROME=/path/to/chrome. No test server or browser driver required.
import test from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { rendererLabPage } from "../ui/boardRenderer/page.ts";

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

test("WebView page renders the examples, edits a live scene and rejects active content", {
  skip: !process.env.LEGATO_CHROME && "set LEGATO_CHROME to run the browser smoke test",
}, async t => {
  const dir = await mkdtemp(join(tmpdir(), "legato-board-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, "board.html");
  const run = "\n(" + verifyRenderer.toString().replaceAll("</script>", "<\\/script>") + ")();\n";
  await writeFile(file, rendererLabPage().replace("</body>", '<script nonce="legatoLocalBoard">' + run + '</script></body>'));
  for (const width of [420, 1100]) {
    const { stdout } = await promisify(execFile)(process.env.LEGATO_CHROME, [
      "--headless", "--disable-background-networking", "--disable-sync", "--no-first-run",
      "--disable-extensions", ...(width < 600 ? ["--force-prefers-reduced-motion"] : []),
      "--user-data-dir=" + join(dir, "profile"),
      "--window-size=" + width + ",760", "--dump-dom", pathToFileURL(file).href,
    ], { timeout: 30000 });
    assert.equal(stdout.match(/<body>([^<]*)<\/body>/)?.[1]?.trim(), "RENDERER_OK");
  }
});
