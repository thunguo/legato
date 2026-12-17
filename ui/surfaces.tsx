import {View,Text,Overlay,Canvas,Scroll,signal,cleanup,windowSize,type JSX,type ViewRef} from "nsh";
import {row,Icon,text,muted,theme as t,flyout,motion,quiet} from "./common";

// Capture the outside press before it reaches the composer, including its Send button.
export function SheetShield(p:{close:()=>void}){
  return <Overlay testID="sheet-shield" focusable={false} onPress={p.close} style={{position:"absolute",top:0,bottom:0,left:0,right:0}}/>;
}

export function Sheet(p:{anchor:ViewRef;close:()=>void;back?:()=>void;top?:boolean;end?:boolean;width:number;children:JSX.Element}){
  const shown=signal(false),above=signal(!!p.top),height=signal(windowSize().height);
  const frame=requestAnimationFrame(()=>shown.set(true));
  cleanup(()=>cancelAnimationFrame(frame));
  const ready=()=>shown()||quiet();
  return <>
    <SheetShield close={p.close}/>
    <Overlay anchor={p.anchor} testID="sheet-surface" placement={p.top?"top":"bottom"} offset={6} margin={12} align={p.end?"end":"start"}
      onPosition={e=>{above.set(e.placement==="top");height.set(e.available.height)}}
      onCancel={()=>p.back?p.back():p.close()}
      style={{...flyout(Math.min(p.width,windowSize().width-24)),opacity:ready()?1:0,transformOrigin:above()?"center bottom":"center top",
        transform:[{translateY:ready()?0:above()?4:-4},{scale:ready()?1:.98}],...motion(180,"opacity, transform")}}>
      <Scroll style={{maxHeight:Math.max(80,Math.min(windowSize().height-42,height()-14))}}>{p.children}</Scroll>
    </Overlay>
  </>;
}

// Animate only the arriving surface. No delayed unmount and no moving click targets.
export function reveal(duration:number,shift=0){
  const visible=signal(false);
  const frame=requestAnimationFrame(()=>visible.set(true));
  cleanup(()=>cancelAnimationFrame(frame));
  return ()=>({
    opacity:visible()||quiet()?1:0.75,
    transform:[{translateY:visible()||quiet()?0:shift}],
    ...motion(duration,"opacity, transform")
  });
}

import {design} from "./design";
export const composerSurface=(focused:boolean,drop:boolean)=>({
  padding:1,borderRadius:design.radius.composer,backgroundColor:drop?t().blue:t().border,
  backgroundImage:focused&&!drop?t().focus:undefined,boxShadow:drop?"0 0 0 3px "+t().blue+"22":focused?t().focusShadow:t().shadow,
  ...motion(120,"backgroundColor, boxShadow")
});

export function CapacityRing(p:{total:number;limit:number;unknown:boolean;highlight?:boolean}){
  return <Canvas style={{width:18,height:18}} draw={g=>{
    const fraction=p.limit?p.total/p.limit:0,angle=Math.PI*2,start=-Math.PI/2;
    g.lineWidth=2;g.lineCap="round";g.beginPath();g.strokeStyle=t().border;g.arc(9,9,6.5,0,angle);g.stroke();
    const color=fraction>1?t().danger:fraction>=.85?t().orange:fraction>=.65||p.highlight?t().blue:t().muted;
    g.strokeStyle=color;
    if(fraction>0){g.beginPath();g.arc(9,9,6.5,start,start+angle*Math.min(1,fraction));g.stroke()}
    if(p.unknown){g.fillStyle=color;g.beginPath();g.arc(9,9,1.6,0,angle);g.fill()}
  }}/>;
}

type Tone="normal"|"active"|"waiting"|"failed"|"done";
export function StateLine(p:{title:string;detail?:string;icon?:string;tone?:Tone;id?:string}){
  const appear=reveal(135,2);
  const color=()=>p.tone==="failed"?t().danger:p.tone==="waiting"?t().orange:p.tone==="done"?t().green:p.tone==="active"?t().blue:t().muted;
  return <View testID={p.id} style={{...row,...appear(),gap:9,minHeight:28}}>
    <If when={p.icon} else={<View style={{width:7,height:7,borderRadius:4,marginHorizontal:4,backgroundColor:color(),...motion(100)}}/>}>
      <Icon name={p.icon!} size={15} color={color()}/>
    </If>
    <View style={{flex:1,gap:3}}>
      <Text style={{...text(13,540,p.tone==="failed"||p.tone==="waiting"?color():t().ink),lineHeight:19}}>{p.title}</Text>
      <If when={p.detail}><Text style={{...muted(12),lineHeight:18}}>{p.detail}</Text></If>
    </View>
  </View>;
}

export function PageHeading(p:{title:string;subtitle?:string;icon?:string}){
  return <View style={{gap:5,flexShrink:1}}>
    <View style={{...row,gap:9}}>
      <If when={p.icon}><Icon name={p.icon!} size={19}/></If>
      <Text style={{...text(21,610),letterSpacing:-.4,flexShrink:1}}>{p.title}</Text>
    </View>
    <If when={p.subtitle}><Text style={{...muted(13),lineHeight:20}}>{p.subtitle}</Text></If>
  </View>;
}
