import test from "node:test";
import assert from "node:assert/strict";
import { boardSuggestion, canStartDrawing, createRunBoards, mergeBoard } from "../ui/stores/runBoard.ts";
import { layoutCard, connector } from "../ui/runBoardLayout.ts";

const frame=(revision,cards=[],id="r")=>({run_id:id,revision,cards,pending:[],run_status:"running",partial_history:false});
const tick=()=>new Promise(resolve=>setImmediate(resolve));
const card=(id,title="")=>({id,title,objects:[],facts:[],edges:[]});

test("changed cards retain order, older revisions cannot overwrite a receipt",()=>{
  const a=card("a"), b=card("b"), c=card("c"), updated=card("a","updated");
  const start=frame(3,[a,b]);
  const next=mergeBoard(start,frame(4,[updated,c]));
  assert.deepEqual(next.cards,[updated,b,c]);
  assert.equal(mergeBoard(next,start),next);
  assert.equal(mergeBoard(next,frame(5,[],"other")),next);
  assert.equal(mergeBoard(next,frame(6)),undefined);
});

test("Codex scenes replace the previous drawing, including after a missed revision",()=>{
  const drawing=(n,title)=>({...frame(n),native_board:true,board_enabled:true,
    scene:{layout:"main",components:{main:{type:"text",data:{title}}}}});
  const initial=drawing(2,"开场"),final=drawing(5,"结果");
  assert.equal(mergeBoard(initial,final),final);
  assert.equal(mergeBoard(final,initial),final);
  assert.equal(mergeBoard(final,{...drawing(6,"其他会话"),run_id:"other"}),final);
});

test("only an explicitly requested live, single Codex run starts a drawing agent",async()=>{
  const run={id:"r",shape:"single",status:"running",primary_agent_id:"codex"};
  const drawing={model:"artist",reasoning_effort:"low"};
  const calls=[];let snapshot,reply;
  const boards=createRunBoards({call:async(method,params)=>{
    calls.push({method,params});
    if(method==="run.board.enable")return new Promise(resolve=>reply=resolve);
    return {board:params.enabled?{...frame(1),native_board:true,board_enabled:false}:null};
  }},m=>snapshot=m.get("r"));
  for(const patch of [{primary_agent_id:"claude"},{shape:"compare"},{shape:"dag"},{shape:"discuss"},
    {status:"queued"},{status:"waiting_approval"},{status:"failed"},{status:"interrupted"},{status:"cancelled"},{status:"succeeded"}]){
    assert.equal(canStartDrawing({...run,...patch}),false);
    await boards.enable({...run,...patch},drawing);
  }
  assert.equal(calls.length,0);
  boards.scope(["r"]);await tick();
  boards.reconnect();await tick();
  assert.deepEqual(calls.map(c=>c.method),["run.board.watch","run.board.watch"]);
  const start=boards.enable(run,drawing);
  await boards.enable(run,drawing);
  const current={...frame(3),native_board:true,board_enabled:true,drawing_state:"active",scene:{title:"progress"}};
  boards.observe(current);
  reply({board:{...current,revision:2,scene:null}});
  await start;
  await boards.enable(run,drawing);
  assert.equal(snapshot,current);
  assert.equal(calls.length,3);
  assert.deepEqual(calls[2],{method:"run.board.enable",params:{run_id:"r",drawing}});
  boards.scope([]);await tick();
  assert.equal(snapshot,undefined);
  assert.deepEqual(calls.at(-1),{method:"run.board.watch",params:{run_id:"r",enabled:false}});
});

test("a late start cannot resurrect a closed board and errors remain retryable",async()=>{
  const run={id:"r",shape:"single",status:"running",primary_agent_id:"codex"};
  let snapshot,reply,attempt=0;
  const boards=createRunBoards({call:async(method,params)=>{
    if(method==="run.board.watch")return {board:params.enabled?frame(1):null};
    if(!attempt++)throw new Error("offline");
    return new Promise(resolve=>reply=resolve);
  }},m=>snapshot=m.get("r"));
  boards.scope(["r"]);await tick();
  await assert.rejects(boards.enable(run,{}),/offline/);
  const start=boards.enable(run,{});
  boards.scope([]);await tick();
  reply({board:{...frame(2),native_board:true,board_enabled:true}});
  await start;
  assert.equal(attempt,2);
  assert.equal(snapshot,undefined);
});

test("only a current, matching suggestion may enter the composer",()=>{
  const view={...frame(4),scene:{layout:"next",components:{
    next:{type:"suggestions",data:{items:[{prompt:"核对测试结果"}]}},
  }}};
  assert.equal(boardSuggestion(view,4,"核对测试结果"),"核对测试结果");
  assert.equal(boardSuggestion(view,3,"核对测试结果"),undefined);
  assert.equal(boardSuggestion(view,4,"替换整个草稿"),undefined);
  assert.equal(boardSuggestion(view,4,{command:"send"}),undefined);
  assert.equal(boardSuggestion(undefined,4,"核对测试结果"),undefined);
});

test("push before snapshot, sequence gap and lost final update all converge",async()=>{
  const opens=[];let view;
  const boards=createRunBoards({call:(_,p)=>new Promise(resolve=>opens.push({p,resolve}))},m=>view=m.get("r"));
  boards.scope(["r","r"]);await tick();
  boards.observe(frame(4,[card("b")]));
  opens[0].resolve({board:frame(3,[card("a")])});await tick();
  assert.deepEqual(view.cards.map(c=>c.id),["a","b"]);
  boards.observe(frame(6));await tick();
  assert.equal(opens.length,2);
  opens[1].resolve({board:frame(6)});await tick();
  boards.reconnect();await tick();
  opens[2].resolve({board:frame(7)});await tick();
  assert.equal(view.revision,7);
  boards.scope([]);await tick();
  assert.equal(opens[3].p.enabled,false);
  boards.observe(frame(8));
  assert.equal(view,undefined);
});

test("a late snapshot cannot reopen a closed round or overwrite a different round",async()=>{
  let first,views;
  const calls=[];
  const boards=createRunBoards({call:(_,p)=>{
    calls.push([p.run_id,p.enabled]);
    if(calls.length===1)return new Promise(resolve=>first=resolve);
    return Promise.resolve({board:p.enabled?frame(2,[],p.run_id):null});
  }},m=>views=m);
  boards.scope(["r"]);await tick();
  boards.scope(["other"]);await tick();
  first({board:frame(1)});await tick();
  assert.deepEqual([...views.keys()],["other"]);
  assert.deepEqual(calls,[["r",true],["other",true],["r",false]]);
  boards.scope(["other"]);await tick();
  assert.equal(calls.length,3);
});

function object(id,props={}) {
  return {id,label:id,shape:"rect",at:{},aspect:[],illustration:true,...props};
}
test("seven cells wrap at narrow widths, anchors retain identity and fit the card",()=>{
  const c=card("a");
  c.objects=[object("g",{shape:"group",layout:"row"}),
    ...Array.from({length:7},(_,i)=>object(String(i),{parent:"g"})),
    object("mid",{parent:"g",shape:"text",at:{above:"5"}})];
  for(const width of [238,420,860]){
    const {boxes,height}=layoutCard(c,width);
    const cells=boxes.slice(1);
    assert.deepEqual(cells.map(x=>x.object.id),["0","1","2","3","4","5","6","mid"]);
    for(const a of cells){
      assert.ok(a.x>=0&&a.x+a.w<=width&&a.y>=0&&a.y+a.h<=height);
      for(const b of cells)if(a!==b)assert.ok(a.x+a.w<=b.x||a.y+a.h<=b.y||b.x+b.w<=a.x||b.y+b.h<=a.y);
    }
    assert.ok(cells[7].y<cells[5].y);
    assert.equal(connector(cells[0],cells[1]).dx,1);
  }
});

test("plane scales locally without moving facts outside their group",()=>{
  const c=card("a");
  c.objects=[object("p",{shape:"group",layout:"plane",aspect:[2,1]}),
    object("line",{shape:"path",parent:"p"}),object("b",{parent:"p",x:1000,y:0}),
    object("d",{hidden:true})];
  const {boxes}=layoutCard(c,440);
  assert.equal(boxes.length,3);
  assert.equal(boxes[1].w,boxes[1].h*2);
  assert.equal(boxes[2].x+boxes[2].w,boxes[1].x+boxes[1].w);
  assert.equal(boxes[2].y,boxes[1].y);
});
