import test from "node:test";
import assert from "node:assert/strict";
import { splitStreamingMarkdown } from "../ui/streamingMarkdown.ts";

test("splitStreamingMarkdown settles completed paragraphs and keeps live tail isolated", () => {
  const md = "# Title\n\nFirst completed paragraph.\n\nSecond paragraph still streaming";
  const res = splitStreamingMarkdown(md);
  assert.deepEqual(res.settled, ["# Title", "First completed paragraph."]);
  assert.equal(res.tail, "Second paragraph still streaming");
});

test("splitStreamingMarkdown never splits inside an unclosed fenced code block", () => {
  const md = "Intro text.\n\n```rust\nfn a() {}\n\nfn b() {";
  const res = splitStreamingMarkdown(md);
  assert.deepEqual(res.settled, ["Intro text."]);
  assert.equal(res.tail, "```rust\nfn a() {}\n\nfn b() {");

  // Once the fence closes and a blank line follows, the code block settles cleanly!
  const closed = md + "\n}\n```\n\nNext paragraph";
  const res2 = splitStreamingMarkdown(closed);
  assert.deepEqual(res2.settled, ["Intro text.", "```rust\nfn a() {}\n\nfn b() {\n}\n```"]);
  assert.equal(res2.tail, "Next paragraph");
});

test("splitStreamingMarkdown handles tilde fences and blank inputs cleanly", () => {
  assert.deepEqual(splitStreamingMarkdown(""), { settled: [], tail: "" });
  const tilde = "Para 1\n\n~~~ts\nconst x = 1;\n\nconst y = 2;\n~~~\n\nTail";
  const res = splitStreamingMarkdown(tilde);
  assert.equal(res.settled.length, 2);
  assert.equal(res.settled[1], "~~~ts\nconst x = 1;\n\nconst y = 2;\n~~~");
  assert.equal(res.tail, "Tail");
});
