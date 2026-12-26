import type { BoardView, DrawingOptions, Run } from "../generated/protocol.ts";
import type { DaemonTransport } from "../transport/daemon.ts";

export function singleCodex(run:Run) {
  return run.shape==="single" && run.primary_agent_id==="codex";
}

export function canStartDrawing(run:Run) {
  return singleCodex(run) && run.status==="running";
}

export function mergeBoard(view: BoardView, delta: BoardView): BoardView | undefined {
  if (delta.run_id !== view.run_id || delta.revision <= view.revision) return view;
  // Codex publishes the entire scene on every revision. Only card deltas need contiguous history.
  if (delta.native_board) return delta;
  if (delta.revision !== view.revision + 1) return;
  const cards = new Map(view.cards.map(card => [card.id,card]));
  for (const card of delta.cards) cards.set(card.id,card);
  return {...delta,cards:[...cards.values()]};
}

// Only the prompt of an existing suggestion on the active revision can
// enter the composer. A page message cannot send it or replace a draft.
export function boardSuggestion(view:BoardView|undefined, revision:unknown, prompt:unknown): string|undefined {
  if (!view?.scene || revision!==view.revision || typeof prompt!=="string" || !prompt.trim() || prompt.length>2000) return;
  type Component = {type:string;data:{items?:{prompt?:string}[]}};
  const {components} = view.scene as {components?:Record<string,Component>};
  if (Object.values(components??{}).some(c=>c?.type==="suggestions" && Array.isArray(c.data?.items)
      && c.data.items.some(item=>item?.prompt===prompt))) return prompt;
}

type Watch = { queued:BoardView[]; loading:boolean; overflow:boolean; generation:number };
export function createRunBoards(
  transport:Pick<DaemonTransport,"call">,
  publish:(boards:ReadonlyMap<string, BoardView>,failed:ReadonlySet<string>)=>void,
) {
  const active=new Map<string,Watch>();
  const enabling=new Set<string>();
  const boards=new Map<string,BoardView>();
  const failures=new Set<string>();
  const tasks=new Map<string,Promise<void>>();
  const emit=()=>publish(new Map(boards),new Set(failures));

  // Keep an old close behind its open, even if the user switches twice before either reply.
  function enqueue(id:string,work:()=>Promise<void>) {
    const task=(tasks.get(id)??Promise.resolve()).then(work).catch(()=>{
      if(active.has(id)){failures.add(id);emit();}
    });
    tasks.set(id,task);
    void task.finally(()=>{if(tasks.get(id)===task)tasks.delete(id);});
  }
  function read(id:string, w:Watch) {
    w.loading=true;w.queued=[];w.overflow=false;
    const generation=++w.generation;
    const current=()=>active.get(id)===w && generation===w.generation;
    enqueue(id,async()=>{
      if(!current())return;
      try {
        const {board}=await transport.call("run.board.watch",{run_id:id,enabled:true});
        if(!current())return;
        if(!board||board.run_id!==id)throw new Error("Missing board");
        let next:BoardView|undefined=board;
        for(const update of w.queued){
          next=mergeBoard(next,update);
          if(!next)break;
        }
        if(!next||w.overflow){read(id,w);return;}
        boards.set(id,next);failures.delete(id);
        w.queued=[];w.loading=false;emit();
      }catch{
        if(current()){w.loading=false;failures.add(id);emit();}
      }
    });
  }
  return {
    // Explicit user action only. Watching (including reconnect and history) is read-only.
    async enable(run:Run,drawing:DrawingOptions) {
      const id=run.id;
      if(!canStartDrawing(run)||boards.get(id)?.board_enabled||enabling.has(id))return;
      enabling.add(id);
      try {
        const {board}=await transport.call("run.board.enable",{run_id:id,drawing});
        if(board?.run_id===id)this.observe(board);
      } finally {
        enabling.delete(id);
      }
    },
    scope(ids:string[]){
      const wanted=new Set(ids);
      let changed=false;
      for(const id of active.keys())if(!wanted.has(id)){
        active.delete(id);boards.delete(id);failures.delete(id);changed=true;
        enqueue(id,async()=>{await transport.call("run.board.watch",{run_id:id,enabled:false});});
      }
      for(const id of wanted)if(!active.has(id)){
        const w:Watch={queued:[],loading:false,overflow:false,generation:0};
        active.set(id,w);read(id,w);
      }
      if(changed)emit();
    },
    observe(delta:BoardView){
      const id=delta.run_id, w=active.get(id);
      if(!w)return;
      if(w.loading){if(w.queued.length>=64)w.overflow=true;else w.queued.push(delta);return;}
      const previous=boards.get(id);
      const next=previous&&mergeBoard(previous,delta);
      if(!next){read(id,w);return;}
      if(previous!==next){boards.set(id,next);emit();}
    },
    reconnect(){for(const [id,w] of active)read(id,w);},
  };
}
