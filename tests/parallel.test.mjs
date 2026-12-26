import test from "node:test";
import assert from "node:assert/strict";
import { elapsed, parallelOrder, state } from "../ui/stores/parallelLogic.ts";
import { activeToolLabel, activityLabel, activityRows } from "../ui/stores/activity.ts";
import { createPreviews } from "../ui/stores/previews.ts";

const row = (id, status="running", updated_at=0) => ({
  thread_id:id, run_id:id+"-1", status, updated_at, started_at:1000,
});

test("parallel sorting prioritizes decisions, failures, active and finished work with stable ties", () => {
  const items = [
    row("done","succeeded",999), row("stopped","cancelled",99), row("queued","queued",2),
    row("new","running",3), row("failed","failed",4), row("old","running",2),
    {...row("ask","running",1),waiting_question:"Proceed?"}, row("interrupt","interrupted",55),
  ];
  assert.deepEqual(parallelOrder(items,["old","queued"],false),
    ["ask","failed","new","old","queued","done","stopped","interrupt"]);
  assert.equal(state(items[6]),"waiting_approval");
});

test("hover holds order but permits removals and new cards, release uses latest order", () => {
  const items = [row("a"),row("b","waiting_approval"),row("c","failed")];
  const held = parallelOrder(items,["a","missing","b"],true);
  assert.deepEqual(held,["a","b","c"]);
  assert.deepEqual(parallelOrder(items,held,false),["b","c","a"]);
});

test("one clock uses wait start, clamps skew and freezes completed durations", () => {
  assert.equal(elapsed(row("a"),1000+3665000),"1:01:05");
  assert.equal(elapsed({...row("a"),waiting_since:5000},9000),"00:04");
  assert.equal(elapsed(row("a"),0),"00:00");
  const done = {...row("d","failed"),finished_at:61000};
  assert.equal(elapsed(done,1000000),"01:00");
  assert.equal(elapsed({...done,finished_at:null},1000000),"—");
});

test("activity titles keep concurrent JS calls distinct and hide stale running rows", () => {
  const a = {run_id:"r", node_id:"n", tool_call_id:"1", kind:"tool_started", label:"js", tool_title:"读取主卷容量"};
  const b = {...a, tool_call_id:"2", tool_title:"统计缓存"};
  const other = {...a, node_id:"other"};
  const done = {...a, kind:"tool_finished", status:"completed"};
  const events = [a,b,other,done];
  assert.deepEqual(activityRows(events), [b,other,done]);
  const retry = {...done, attempt_epoch:2};
  assert.deepEqual(activityRows([a,retry]), [a,retry]);
  assert.equal(events.length, 4);
  assert.equal(activityLabel(done), "读取主卷容量");
  assert.equal(activityLabel({label:"js", tool_title:"  "}), "js");
  assert.equal(activityLabel({label:"Shell", detail:"private"}), "Shell");
  assert.equal(activeToolLabel([a,b,done],1),"统计缓存");
  assert.equal(activeToolLabel([a,done],1),"");
  assert.equal(activeToolLabel([{...b,run_epoch:1},{kind:"thinking_delta",label:"private"}],2),"");
});

const wait = () => new Promise(resolve => setTimeout(resolve,65));
test("one watch and batched snapshot, scoped refresh, live action, reconnect and cleanup", async () => {
  const calls = [];
  let latest;
  const previews = createPreviews({async call(method,p){
    calls.push([method,p]);
    return p.thread_ids ? {previews:p.thread_ids.map(id => row(id))} : p;
  }}, rows => { latest=rows; });
  previews.scope(null);
  assert.equal(calls.length,0);
  previews.scope(["a","b"]);
  previews.scope(["b","a"]);
  await wait();
  assert.deepEqual(calls,[["thread.preview.watch",{enabled:true}],["thread.preview.list",{thread_ids:["a","b"]}]]);
  previews.observe({event:"run_activity",data:{thread_id:"a",run_id:"a-1",kind:"tool_started",label:"读取",path:"/tmp/main.rs"}});
  previews.observe({event:"run_activity",data:{thread_id:"a",run_id:"a-1",kind:"thinking_delta",label:"private"}});
  assert.equal(latest.get("a").current_action,"读取 · main.rs");
  const js = {thread_id:"a",run_id:"a-1",label:"js",tool_title:"读取主卷容量"};
  for (const kind of ["tool_started","tool_finished"]) {
    previews.observe({event:"run_activity",data:{...js,kind}});
    assert.equal(latest.get("a").current_action, "读取主卷容量");
  }
  previews.observe({event:"run_activity",data:{...js,kind:"tool_started",tool_title:undefined}});
  assert.equal(latest.get("a").current_action, "js");
  for (const id of ["b","b","elsewhere"]) previews.observe({event:"thread_stage_summary_changed",data:{thread_id:id}});
  await wait();
  assert.deepEqual(calls.slice(2),[["thread.preview.list",{thread_ids:["b"]}]]);
  previews.scope(["b"]);
  assert.equal(latest.has("a"),false);
  previews.reconnect();
  await wait();
  assert.deepEqual(calls.slice(3),[["thread.preview.watch",{enabled:true}],["thread.preview.list",{thread_ids:["b"]}]]);
  previews.scope(null);
  previews.observe({event:"run_updated",data:{thread_id:"b"}});
  await wait();
  assert.deepEqual(calls.slice(5),[["thread.preview.watch",{enabled:false}]]);
  assert.equal(latest.size,0);
});

test("late preview responses cannot restore a previous workspace", async () => {
  const pending = [];
  const previews = createPreviews({async call(method,p) {
    if (method.endsWith(".watch")) return p;
    return new Promise(resolve => pending.push(resolve));
  }}, rows => assert.equal(rows.has("a"),false));
  previews.scope(["a"]);
  await wait();
  previews.scope(["b"]);
  pending.shift()({previews:[row("a")]});
  await wait();
  previews.scope(null);
  pending.shift()({previews:[row("b")]});
  await wait();
});
