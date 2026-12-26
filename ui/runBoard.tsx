import { Animated, createAnimatedValue, type AnimatedValue, Canvas, List, Scroll, Text, View, cleanup, computed, effect, signal, type CanvasRenderingContext2D, type ListRef, type ViewRef } from "nsh";
import { currentWindow } from "nsh/desktop";
import { Button as Control } from "nsh-longbridge";
import { actionLayout, radii } from "./design";
import { Button, Icon, column, mono, motion, muted, quiet, reflow, row, text, theme as t } from "./common";
import type { Client } from "./client";
import type { BoardCard, BoardFact, Run } from "./generated/protocol.ts";
import { tr } from "./i18n/index.ts";
import { connector, layoutCard, type Drawing } from "./runBoardLayout";
import { runBoards, runBoardErrors, runBoardViews, v2PatchDiff, v2RunsForThread, v2ThreadUuidForSession, v2TurnNumForRun, watchRunBoards } from "./v2Bridge";

function state(s:string) {
  switch (s) {
    case "running":return [tr("执行中","Running"),t().primary];
    case "queued":return [tr("排队中","Queued"),t().queue];
    case "waiting_approval":case "pending":return [tr("待确认","Pending"),t().warning];
    case "succeeded":case "completed":return [tr("已完成","Completed"),t().success];
    case "failed":return [tr("失败","Failed"),t().danger];
    case "declined":case "rejected":return [tr("已拒绝","Declined"),t().warning];
    case "cancelled":return [tr("已取消","Cancelled"),t().muted];
    case "interrupted":return [tr("已中断","Interrupted"),t().warning];
    case "note":return [tr("公开说明","Explanation"),t().muted];
    case "observed":return [tr("涉及文件","File referenced"),t().muted];
    case "plan":return [tr("计划","Plan"),t().muted];
    case "approved":return [tr("已批准","Approved"),t().success];
    case "applied":return [tr("已应用","Applied"),t().success];
    case "asking":return [tr("待回答","Needs input"),t().warning];
    case "needs_redo":return [tr("需重新确认","Confirm again"),t().warning];
    case "awaiting_delivery":return [tr("等待送达","Awaiting delivery"),t().warning];
    case "resolved":return [tr("已处理","Resolved"),t().muted];
    case "expired":return [tr("已过期","Expired"),t().muted];
    case "skipped":return [tr("已跳过","Skipped"),t().muted];
    case "passed":return [tr("已通过","Passed"),t().success];
    case "draft":return [tr("草稿","Draft"),t().muted];
    case "conflict":return [tr("有冲突","Conflict"),t().danger];
    case "reverted":return [tr("已撤销","Reverted"),t().muted];
    case "unknown":return [tr("结果未知","Unknown outcome"),t().muted];
    default:return [s,t().muted];
  }
}

function draw(cx:CanvasRenderingContext2D,card:BoardCard,scene:Drawing,
  added:ReadonlySet<string>,opacity:AnimatedValue) {
  const boxes=new Map(scene.boxes.map(b=>[b.object.id,b]));
  for(const {object:o,x,y,w,h} of scene.boxes) {
    if(o.shape==="text"||o.source)continue;
    cx.globalAlpha=added.has(o.id)?opacity:1;
    const accent=o.tone==="accent";
    cx.strokeStyle=accent?t().primary:o.shape==="path"?t().muted:t().border;
    cx.fillStyle=accent?t().primarySubtle:o.shape==="group"?t().fill:t().paper;
    cx.lineWidth=accent?2:1;
    cx.beginPath();
    if(o.shape==="path"){
      for(const seg of o.segments){
        const p=seg.points.map((v,i)=>i%2?y+v*h/1000:x+v*w/1000);
        if(seg.op==="M")cx.moveTo(p[0],p[1]);
        if(seg.op==="L")cx.lineTo(p[0],p[1]);
        if(seg.op==="C")cx.bezierCurveTo(p[0],p[1],p[2],p[3],p[4],p[5]);
        if(seg.op==="Z")cx.closePath();
      }
    }else{
      if(o.shape==="ellipse")cx.ellipse(x+w/2,y+h/2,w/2-0.5,h/2-0.5,0,0,Math.PI*2);
      else if(o.shape==="diamond"){
        cx.moveTo(x+w/2,y);cx.lineTo(x+w,y+h/2);cx.lineTo(x+w/2,y+h);cx.lineTo(x,y+h/2);cx.closePath();
      }else cx.roundRect(x+0.5,y+0.5,w-1,h-1,Math.min(10,w/2,h/2));
      cx.fill();
    }
    cx.stroke();
  }
  cx.lineWidth=1.5;
  for(const edge of card.edges) {
    const a=boxes.get(edge.from),b=boxes.get(edge.to);
    if(!a||!b)continue;
    const {x,y,u,v,dx,dy}=connector(a,b);
    cx.globalAlpha=added.has(edge.id)?opacity:1;
    const dashed=edge.relation==="illustrates";
    cx.strokeStyle=dashed?t().primary:t().muted;
    cx.setLineDash(dashed?[4,3]:[]);
    cx.beginPath();cx.moveTo(x,y);
    if(dx)cx.bezierCurveTo((x+u)/2,y,(x+u)/2,v,u,v);
    else cx.bezierCurveTo(x,(y+v)/2,u,(y+v)/2,u,v);
    cx.stroke();cx.setLineDash([]);
    if(dashed)continue;
    cx.beginPath();cx.moveTo(u-5*dx+3*dy,v-5*dy+3*dx);cx.lineTo(u,v);
    cx.lineTo(u-5*dx-3*dy,v-5*dy-3*dx);cx.stroke();
  }
}

function Fact(p:{fact:BoardFact;select:()=>void;active:boolean}){
  const meta=computed(()=>state(p.fact.status));
  return <Control variant="ghost" testID={"board-fact-"+p.fact.id} onPress={p.select}
    accessibilityLabel={p.fact.label+" · "+meta()[0]} expanded={p.active}
    style={[actionLayout.stack,{height:70,gap:4,justifyContent:"center",paddingHorizontal:12,
      borderRadius:radii.field,borderWidth:1,borderColor:p.active?meta()[1]:t().border,
      backgroundColor:p.active?t().primarySubtle:t().paper,...motion(170)}]}>
    <Text style={{...text(13,550),numberOfLines:2}}>{p.fact.label}</Text>
    <Text style={{...text(11,550,meta()[1]),numberOfLines:1,...motion(180,"color")}}>{meta()[0]}</Text>
  </Control>;
}

function Evidence(p:{fact:BoardFact;c:Client}){
  const diff=signal("");
  async function open(){
    const id=p.fact.patch_id;
    if(!id)return;
    const change=p.c.changes().find(e=>e.data.key===id);
    if(change){p.c.show("diff",change.id);return;}
    diff.set(tr("加载中…","Loading…"));
    try{diff.set((await v2PatchDiff(id)).diff_text||tr("无差异","No diff"));}
    catch{diff.set(tr("无法读取差异","Diff unavailable"));}
  }
  return <View testID="board-evidence" style={{padding:12,gap:8,backgroundColor:t().fill,borderRadius:radii.field}}>
    <Text style={muted(11,600)}>{tr("执行依据","Evidence")+" · "+state(p.fact.status)[0]}</Text>
    <Text style={text(13)}>{p.fact.detail||p.fact.label}</Text>
    <If when={p.fact.patch_id}><Button id="board-diff" label={tr("查看差异","View diff")} action={()=>void open()}/></If>
    <If when={diff()}><Scroll style={{maxHeight:250}}><Text style={mono()}>{diff()}</Text></Scroll></If>
  </View>;
}

export function BoardDiagram(p:{card:BoardCard;c:Client}){
  const width=signal(0),selected=signal("");
  const scene=computed(()=>layoutCard(p.card,width()));
  const facts=computed(()=>new Map(p.card.facts.map(f=>[f.id,f])));
  const choose=(id:string)=>selected.set(selected()===id?"":id);
  const initial=p.card;
  const opacity=createAnimatedValue(1);
  let before=initial;
  const added=computed(()=>{
    const current=p.card;
    const ids=new Set([...current.objects.slice(before.objects.length),...current.edges.slice(before.edges.length)].map(v=>v.id));
    before=current;
    return ids;
  });
  effect(()=>{
    if(!added().size||quiet()){opacity.set(1);return;}
    opacity.set(0);
    const fade=Animated.timing(opacity,{toValue:1,duration:180,easing:"linear"});
    void fade.start();
    return ()=>fade.stop();
  });
  return <View style={{gap:8}}>
    <View testID={"diagram-"+p.card.id} onLayout={e=>width.set(Math.max(1,Math.floor(e.bounds.size.width)))}
      style={{height:width()?scene().height:1}}>
      <If when={width()>0}>
        <Canvas style={{position:"absolute",top:0,left:0,right:0,bottom:0}} draw={cx=>draw(cx,p.card,scene(),added(),opacity)}/>
        <Each of={scene().boxes.filter(b=>b.object.shape!=="path"||b.caption)} key={b=>b.object.id}>{box=>{
          const o=()=>box().object;
          const source=()=>facts().get(o().source??"");
          const group=()=>o().shape==="group";
          const appear=signal(!quiet()&&added().has(o().id));
          let ref:ViewRef|undefined;
          if(appear()){
            const frame=requestAnimationFrame(()=>appear.set(false));
            cleanup(()=>cancelAnimationFrame(frame));
          }
          effect(()=>{box();if(initial!==p.card)reflow(ref);});
          return <View ref={v=>ref=v} testID={"board-object-"+o().id}
            style={{position:"absolute",left:box().x,top:box().y,width:box().w,height:group()?32:box().h,
              justifyContent:"center",opacity:appear()?0:o().tone==="muted"?0.58:1,...motion(170,"opacity")}}>
            <If when={source()} else={
              <View style={{...row,gap:5,justifyContent:group()?"flex-start":"center",paddingHorizontal:group()?12:4}}>
                <If when={box().caption}><Text style={text(11,600,t().primary)}>{tr("示意","Example")}</Text></If>
                <Text style={{...text(12,o().tone==="accent"?650:500),numberOfLines:group()?1:3,flexShrink:1}}>{o().label}</Text>
              </View>
            }>{f=><Fact fact={f()} active={selected()===f().id} select={()=>choose(f().id)}/>}</If>
          </View>;
        }}</Each>
      </If>
    </View>
    <Each of={p.card.facts.filter(f=>f.id===selected())} key={f=>f.id}>{f=><Evidence fact={f()} c={p.c}/>}</Each>
  </View>;
}

type Entry={key:string;run:Run;number:number;history:boolean;card?:BoardCard;pending?:BoardFact[]};
export type BoardPosition={key:string;inset:number};
export function RunBoard(p:{c:Client;chat:()=>void;positions:Map<number,BoardPosition>}){
  const c=p.c,session=c.sid(),win=currentWindow();
  const saved=p.positions.get(session);
  const expanded=signal(new Set(saved?[saved.key.split("/")[0]]:[])), folded=signal(new Set<string>());
  const toggle=(list:typeof folded,id:string)=>{
    const next=new Set(list());if(!next.delete(id))next.add(id);list.set(next);
  };
  const runs=computed(()=>{
    c.data();
    const id=v2ThreadUuidForSession(session);
    return id?[...v2RunsForThread(id)].sort((a,b)=>a.created_at-b.created_at):[];
  });
  const latest=()=>runs().at(-1);
  const prompts=computed(()=>new Map(c.stream().map(turn=>[turn.turn,turn.prompt])));
  const visible=()=>{
    const state=win.state();
    return c.sid()===session&&c.page()==="chat"&&!c.compactPanel()&&(!state||state.visible&&!state.minimized);
  };
  effect(()=>watchRunBoards(visible()?runs().filter(r=>r===latest()||expanded().has(r.id)).map(r=>r.id):[]));
  cleanup(()=>watchRunBoards([]));
  const attention=()=>latest()?.status==="waiting_approval"||c.threadAttention().some(a=>a.blocking&&["pending","asking","needs_redo","awaiting_delivery"].includes(a.status))||c.data().inbox.some(q=>q.session===session);
  const rows=computed(()=>{
    const entries:Entry[]=[];
    runs().forEach((run,i)=>{
      const history=run!==latest(),base={run,number:i+1,history};
      entries.push({...base,key:run.id});
      if(history&&!expanded().has(run.id))return;
      const view=runBoardViews().get(run.id);
      if(!view)return;
      for(const card of view.cards)entries.push({...base,key:run.id+"/"+card.id,card});
      if(view.pending.length)entries.push({...base,key:run.id+"/pending",pending:view.pending});
    });
    return entries;
  });
  let list:ListRef|undefined,restoring=!!saved,frame=0,serial=0;
  const follow=signal(!saved);
  cleanup(()=>{serial++;cancelAnimationFrame(frame);});
  effect(()=>{
    const items=rows();
    if(!items.length)return;
    const index=items.findIndex(x=>x.key===saved?.key);
    cancelAnimationFrame(frame);
    frame=requestAnimationFrame(()=>{
      if(restoring&&saved){
        if(index<0&&!runBoardViews().has(saved.key.split("/")[0]))return;
        list?.scrollToIndex({index:index<0?items.length-1:index,viewPosition:0,viewOffset:-saved.inset,animated:false});
        restoring=false;
      }else if(follow())list?.scrollToEnd({animated:false});
    });
  });
  return <View testID="run-board" style={{flex:1,minHeight:0}}>
    <If when={attention()}>
      <View style={{...row,paddingHorizontal:18,paddingVertical:8,backgroundColor:t().warningSubtle}}>
        <Text style={{...text(13,600,t().warning),flex:1}}>{tr("有问题需要你确认","Your input is needed")}</Text>
        <Button id="board-return" label={tr("回到对话处理","Return to chat")} action={p.chat}/>
      </View>
    </If>
    <List ref={v=>list=v} testID="board-list" each={rows()} keyExtractor={v=>v.key} estimatedItemSize={162}
      style={{flex:1}} contentStyle={{paddingHorizontal:18,paddingVertical:16}} initialScrollAtEnd={!saved}
      maintainVisibleContentPosition={{autoscrollToBottomThreshold:0.08,animated:false}}
      empty={<Text style={muted(13)}>{tr("任务启动后，执行过程会显示在这里。","Execution will appear here when a task starts.")}</Text>}
      onScroll={e=>{
        if(restoring||!e.size.height||c.sid()!==session)return;
        const token=++serial;
        const end=e.contentSize.height-e.size.height-e.offset.y<48;
        follow.set(end);
        if(end)p.positions.delete(session);
        else void list?.measureScrollPosition().then(pos=>{
          if(!pos||token!==serial)return;
          const key=rows()[pos.index]?.key;
          if(key)p.positions.set(session,{key,inset:pos.offset});
        });
      }}>
      {item=>{
        const id=()=>item().run.id,view=()=>runBoardViews().get(id());
        const prompt=()=>prompts().get(v2TurnNumForRun(id()))||tr("执行记录","Execution history");
        const opened=()=>!item().history||expanded().has(id());
        const meta=()=>state(view()?.run_status??item().run.status);
        const closed=()=>folded().has(item().key);
        const selected=signal("");
        return <View style={{...column,paddingBottom:12}}>
          <If when={!item().card&&!item().pending}>
            <Control variant="ghost" size="sm" testID={"board-round-"+id()} expanded={opened()} disabled={!item().history}
              accessibilityLabel={prompt()} onPress={()=>{follow.set(false);toggle(expanded,id());}}
              style={[actionLayout.row,{...row,gap:8,paddingHorizontal:4}]}>
              <Icon name={opened()?"chevron_down":"chevron_right"} size={14}/>
              <Text style={muted(12,550)}>{tr("第 ","Round ")+item().number+tr(" 轮","")}</Text>
              <Text style={{...text(13,550),flex:1,numberOfLines:1}}>{prompt()}</Text>
              <Text style={text(12,550,meta()[1])}>{meta()[0]}</Text>
            </Control>
            <If when={opened()}>
              <If when={runBoardErrors().has(id())} else={
                <If when={!view()||!view()?.cards.length&&!view()?.pending.length}>
                  <Text style={muted()}>{!view()?tr("正在读取白板…","Loading…"):tr("暂无执行记录","No recorded actions yet")}</Text>
                </If>
              }><Button label={tr("重新加载白板","Reload whiteboard")} action={()=>runBoards.reconnect()}/></If>
              <If when={view()?.partial_history}><Text style={muted()}>{tr("部分早期记录已不可用","Some earlier events are unavailable")}</Text></If>
            </If>
          </If>
          <If when={item().card}>{card=>
            <View style={{padding:12,gap:8,backgroundColor:t().raised,borderRadius:radii.sheet,borderWidth:1,borderColor:t().line}}>
              <Control variant="ghost" size="sm" testID={"board-title-"+card().id} expanded={!closed()}
                accessibilityLabel={card().title} onPress={()=>toggle(folded,item().key)} style={[actionLayout.row,{...row,gap:6}]}>
                <Icon name={closed()?"chevron_right":"chevron_down"} size={14}/>
                <Text style={{...text(14,600),flex:1,numberOfLines:2}}>{card().title}</Text>
              </Control>
              <If when={!closed()}><BoardDiagram card={card()} c={c}/></If>
            </View>
          }</If>
          <If when={item().pending}>{pending=>
            <View style={{gap:6}}>
              <Text style={muted(12,550)}>{tr("待归类","Organizing")}</Text>
              <Each of={pending()} key={f=>f.id}>{f=>
                <View><Fact fact={f()} active={selected()===f().id} select={()=>selected.set(selected()===f().id?"":f().id)}/>
                  <If when={selected()===f().id}><Evidence fact={f()} c={c}/></If>
                </View>
              }</Each>
            </View>
          }</If>
        </View>;
      }}
    </List>
    <If when={!follow()}><View style={{alignSelf:"center",paddingBottom:8}}>
      <Button id="board-latest" label={tr("回到最新","Jump to latest")} action={()=>{follow.set(true);list?.scrollToEnd({animated:!quiet()});}}/>
    </View></If>
  </View>;
}
