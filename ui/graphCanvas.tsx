import {zoomOffset} from "./workbench";
import {batch,Canvas,View,Text,signal,computed,PanResponder,effect,untracked} from "nsh";
import {type Client,type Harness,nameOf} from "./client";
import {type Graph,type Node,kinds,phase,conditions} from "./flow";
import {Button,Icon,IconButton,row,muted,text,theme as t,center,ring,motion,quiet} from "./common";

const W=202,H=82,GAP=42;
export function arrange(g:Graph){
 const byId=new Map(g.nodes.map(n=>[n.id,n])),levels=new Map<string,number>(),path=new Set<string>();
 function depth(k:string):number{
   if(levels.has(k))return levels.get(k)!;
   const n=byId.get(k);
   if(!n||path.has(k))return 0;
   path.add(k);
   const pos=n.deps.length?1+Math.max(...n.deps.map(depth)):0;
   path.delete(k);levels.set(k,pos);return pos;
 }
 const lanes=g.nodes.map(n=>depth(n.id)),counts=new Map<number,number>(),used=new Map<number,number>();
 for(const level of lanes)counts.set(level,(counts.get(level)||0)+1);
 const count=Math.max(1,...counts.values());
 return g.nodes.map((n,i)=>{
   const level=lanes[i],peers=counts.get(level)!,column=used.get(level)||0;
   used.set(level,column+1);
   return {id:n.id,x:n.x??((count-peers)/2+column)*(W+30),y:n.y??lanes[i]*(H+GAP)};
 });
}
type Props={c:Client};
type Point={x:number;y:number};
function MoveNode(p:Props&{n:Node;pos:Point;zoom:number;move:(x:number,y:number)=>void;end:()=>void}){
 const wf=p.c.wf;
 const active=()=>wf.selection()===p.n.id;
 const state=()=>wf.run()?.version===wf.number()?wf.run()?.steps[p.n.id]:undefined;
 const tone=()=>state()?.state==="done"&&state()?.pass!==false?t().green:state()?.state==="active"&&state()?.phase!=="choice"&&state()?.phase!=="waiting"?t().blue:state()&&state()?.state!=="skipped"?t().orange:t().muted;
 const named=()=>p.n.kind==="compare"?p.n.team?.map(m=>nameOf(m.harness)||"待绑定").join(" + "):p.n.kind==="human"?"由你决定":p.n.kind==="check"?"本机命令":nameOf(p.n.harness)||"待绑定";
 const pan=PanResponder.create({onMoveShouldSetPanResponder:(_,e)=>Math.abs(e.dx)+Math.abs(e.dy)>4,
   onPanResponderMove:(_,e)=>p.move(e.dx/p.zoom,e.dy/p.zoom),onPanResponderRelease:()=>p.end(),onPanResponderTerminate:()=>p.end()});
 function choose(){
   if(wf.source()){wf.link(wf.source(),p.n.id);wf.source.set("");return;}
   wf.selection.set(active()?"":p.n.id);
 }
 return <View {...pan.panHandlers} role="button" testID={"node-"+p.n.id} onPress={choose} focusVisibleStyle={ring()} accessibilityState={{selected:active()}}
   accessibilityLabel={[p.n.title,named(),state()?phase(state()):kinds[p.n.kind]].join(" · ")}
   tooltip={p.n.prompt||"编辑步骤"} style={{position:"absolute",left:p.pos.x,top:p.pos.y,
    width:W*p.zoom,height:H*p.zoom,padding:11*p.zoom,gap:6*p.zoom,backgroundColor:active()?t().faint:t().raised,borderRadius:14*p.zoom,...motion(100,"backgroundColor, borderColor"),
    borderColor:active()||wf.source()===p.n.id?t().blue:t().border,borderWidth:active()?1.5:1,boxShadow:active()?"0 0 0 3px "+t().blue+"18":"0 2px 6px #0000000a"}}
   hoverStyle={{borderColor:t().blue}}>
    <View style={{...row,gap:5*p.zoom}}>
      <Icon name={p.n.kind==="compare"?"git_branch":p.n.kind==="human"?"inbox":p.n.kind==="check"?"terminal":p.n.harness||"circle_alert"} size={16*p.zoom}/>
      <Text style={{...text(13*p.zoom,600),flex:1,numberOfLines:1}}>{p.n.title||"未命名"}</Text>
      <View style={{width:6*p.zoom,height:6*p.zoom,borderRadius:5,backgroundColor:tone()}}/>
    </View>
    <Text style={{...muted(11*p.zoom),numberOfLines:1}}>{named()}</Text>
    <View style={{...row,gap:5}}>
      <Text style={text(11*p.zoom,500,tone())}>{state()?phase(state()):kinds[p.n.kind]}</Text>
      <View style={{flex:1}}/>
      <Text style={muted(10*p.zoom)}>{p.n.deps.length?conditions[p.n.condition||"all"]:"起点"}</Text>
    </View>
 </View>;
}

export function GraphCanvas(p:Props){
 const {c}=p,w=c.wf;
 const width=signal(480),height=signal(470),scale=signal(0),offset=signal({x:0,y:0}),drag=signal({id:"",x:0,y:0});
 const layout=computed(()=>arrange(w.graph()));
 const bounds=computed(()=>{
   const xs=layout().map(n=>n.x),ys=layout().map(n=>n.y);
   const left=Math.min(...xs,0),top=Math.min(...ys,0);
   return {x:left,y:top,w:Math.max(...xs,0)+W-left,h:Math.max(...ys,0)+H-top};
 });
 const zoom=computed(()=>scale()||Math.max(.36,Math.min(1,(width()-42)/bounds().w,(height()-74)/bounds().h)));
 const follow=signal(false);
 function fit(){follow.set(false);scale.set(0);offset.set({x:0,y:0});}
 const key=()=>[c.sid(),w.fid(),w.number(),w.run()?.id||0].join("/");
 effect(()=>{
   const saved=w.viewports.get(key());follow.set(!!saved?.follow);scale.set(saved?.scale||0);offset.set(saved?.offset||{x:0,y:0});
 });
 effect(()=>{w.viewports.set(key(),{scale:scale(),offset:offset(),follow:follow()})});
 const canFollow=()=>!w.draft()&&w.run()?.version===w.number()&&w.run()?.state==="running";
 effect(()=>{
   if(!follow()||!canFollow())return;
   const node=layout().find(n=>w.stateOf(n.id)?.state==="active");
   if(!node)return;
   const box=bounds(),z=zoom();
   const x=(box.x+box.w/2-node.x-W/2)*z,y=(box.y+box.h/2-node.y-H/2)*z;
   const prev=untracked(offset);
   if(prev.x===x&&prev.y===y)return;
   if(quiet()){offset.set({x,y});return}
   // Pan the nodes and their canvas edges together. A new step or manual gesture
   // cancels this effect at its current frame, with no delayed recenter.
   let frame=0;
   const start=Date.now();
   function tick(){
     const t=Math.max(0,Math.min(1,(Date.now()-start)/240));
     const rest=(1-t)**3;
     offset.set({x:x+(prev.x-x)*rest,y:y+(prev.y-y)*rest});
     if(t<1)frame=requestAnimationFrame(tick);
   }
   frame=requestAnimationFrame(tick);
   return ()=>cancelAnimationFrame(frame);
 });
 const positions=computed(()=>layout().map(n=>({
   id:n.id,x:width()/2+offset().x+(n.x+(drag().id===n.id?drag().x:0)-bounds().x-bounds().w/2)*zoom(),
   y:(height()-44)/2+offset().y+(n.y+(drag().id===n.id?drag().y:0)-bounds().y-bounds().h/2)*zoom()
 })));
 const points=computed(()=>new Map(positions().map(n=>[n.id,n])));
 const pos=(k:string)=>points().get(k)??{x:0,y:0};
 let start={x:0,y:0};
 const pan=PanResponder.create({onStartShouldSetPanResponder:()=>true,onPanResponderGrant:()=>{start=offset()},
    onPanResponderMove:(_,e)=>{follow.set(false);offset.set({x:start.x+e.dx,y:start.y+e.dy})}});
 function moveEnd(){
   const d=drag(),from=layout().find(n=>n.id===d.id);
   if(from){
     // Freeze auto-layout coordinates on the first drag.
     const nodes=w.graph().nodes.map((n,i)=>{const q=layout()[i];return {...n,x:q.x+(n.id===d.id?d.x:0),y:q.y+(n.id===d.id?d.y:0)};});
     const z=zoom(),b=bounds();scale.set(z);drag.set({id:"",x:0,y:0});w.change({...w.graph(),nodes});
     offset.update(o=>({x:o.x+(bounds().x-b.x+(bounds().w-b.w)/2)*z,y:o.y+(bounds().y-b.y+(bounds().h-b.h)/2)*z}));
   }
 }
 function setZoom(z:number,point?:Point){
   const next=Math.max(.25,Math.min(1.6,z)),ratio=next/zoom();
   const anchor=point?{x:point.x-width()/2,y:point.y-(height()-44)/2}:{x:0,y:0};
   batch(()=>{follow.set(false);offset.set(zoomOffset(offset(),anchor,ratio));scale.set(next)});
 }
 return <View testID="graph-canvas" onPinch={e=>{if(e.delta)setZoom(zoom()*(1+e.delta),e.position)}} onLayout={e=>{width.set(e.bounds.size.width);height.set(e.bounds.size.height)}} style={{flex:1,minHeight:100,overflow:"hidden",backgroundColor:t().paper}}>
   <Canvas {...pan.panHandlers} style={{position:"absolute",left:0,top:0,right:0,bottom:0}}
    onPinchEnd={e=>setZoom(zoom()*e.scale)} draw={(cx,size)=>{
      const z=zoom();cx.fillStyle=t().line;
      for(let i=offset().x%20;i<size.width;i+=20)for(let j=offset().y%20;j<size.height;j+=20)cx.fillRect(i,j,1.4,1.4);
      for(const n of w.graph().nodes)for(const parent of n.deps){
        if(!points().has(parent))continue;
        const a=pos(parent),b=pos(n.id),x=a.x+W*z/2,y=a.y+H*z,u=b.x+W*z/2,v=b.y;
        const color=w.selection()===n.id||w.selection()===parent?t().blue:w.stateOf(parent)?.state==="done"?t().green:t().muted+"80";
        cx.strokeStyle=color;cx.lineWidth=1.3;cx.beginPath();cx.moveTo(x,y);cx.bezierCurveTo(x,y+Math.max(18,(v-y)/2),u,v-Math.max(18,(v-y)/2),u,v);cx.stroke();
        cx.beginPath();cx.moveTo(u-3,v-5);cx.lineTo(u,v-1);cx.lineTo(u+3,v-5);cx.stroke();
      }
    }}/>
   <Each of={w.graph().nodes} key={n=>n.id}>{n=>
     <MoveNode c={c} n={n()} pos={pos(n().id)} zoom={zoom()} move={(x,y)=>{follow.set(false);drag.set({id:n().id,x,y})}} end={moveEnd}/>
   }</Each>
   <View style={{position:"absolute",bottom:10,alignSelf:"center",...row,gap:3,backgroundColor:t().raised,borderRadius:12,padding:3,borderWidth:1,borderColor:t().line,boxShadow:t().shadow}}>
     <View role="button" testID="zoom-out" focusVisibleStyle={ring()} hoverStyle={{backgroundColor:t().hover}} accessibilityLabel="缩小" onPress={()=>setZoom(zoom()/1.2)} style={{...center,borderRadius:9,width:30,height:30}}><Text style={text(18)}>−</Text></View>
     <View role="button" testID="zoom-fit" focusVisibleStyle={ring()} style={{...center,width:44,height:30,borderRadius:8}} hoverStyle={{backgroundColor:t().hover}} onPress={fit} accessibilityLabel="适合窗口" tooltip="适合窗口"><Text style={muted(12,550)}>{Math.round(zoom()*100)}%</Text></View>
     <IconButton id="zoom-in" icon="plus" label="放大" size={14} action={()=>setZoom(zoom()*1.2)}/>
     <IconButton disabled={!w.undoList().length} icon="rotate_ccw" label="撤销编辑" size={14} action={w.undo}/>
     <IconButton icon="git_branch" label="自动排列" size={15} action={()=>{w.change({...w.graph(),nodes:w.graph().nodes.map(n=>({...n,x:undefined,y:undefined}))});fit()}}/>
     <Button label="加节点" id="add-node" action={()=>w.add("","新步骤",c.target())}/>
   </View>
   <If when={canFollow()&&!w.source()}>
     <View style={{position:"absolute",top:9,right:10}}>
       <Button id="follow-active" icon="activity" primary={follow()} label={follow()?"停止跟随":"跟随执行"} action={()=>follow.set(!follow())}/>
     </View>
   </If>
   <If when={w.source()}><View style={{position:"absolute",top:8,alignSelf:"center"}}><Button label="点选下游节点 · 取消连线" action={()=>w.source.set("")}/></View></If>
 </View>;
}
