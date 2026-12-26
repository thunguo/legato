import test from "node:test";
import assert from "node:assert/strict";
import { createRunBoards, mergeBoard } from "../ui/stores/runBoard.ts";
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
