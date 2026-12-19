import {radii} from "./design";
import {Spinner} from "nsh-longbridge";
import {View,Text,Overlay,Canvas,Scroll,signal,cleanup,windowSize,type JSX,type MouseEvent,type ViewRef} from "nsh";
import {row,Icon,text,muted,theme as t,flyout,motion,quiet} from "./common";

// Capture the outside press before it reaches the composer, including its Send button.
export function SheetShield(p:{close:()=>void;onMouseMove?:(e:MouseEvent)=>void}){
  return <Overlay testID="sheet-shield" focusable={false} onPress={p.close} onMouseMove={p.onMouseMove} style={{position:"absolute",top:0,bottom:0,left:0,right:0}}/>;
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

export function CapacityRing(p:{total:number;limit:number;unknown:boolean;highlight?:boolean}){
  return <Canvas style={{width:16,height:16}} draw={g=>{
    const fraction=p.limit?p.total/p.limit:0,angle=Math.PI*2,start=-Math.PI/2;
    g.lineWidth=1.85;g.lineCap="round";
    const color=fraction>1?t().danger:fraction>=.85?t().warning:fraction>=.65||p.highlight?t().primary:t().muted;
    if(p.unknown&&!p.limit){
      // Open segmented gauge for unknown capacity instead of a solid radio-like dot.
      g.strokeStyle=t().border;
      g.beginPath();g.arc(8,8,5.8,start+.25,start+Math.PI-.25);g.stroke();
      g.beginPath();g.arc(8,8,5.8,start+Math.PI+.25,start+angle-.25);g.stroke();
      if(p.highlight||p.total>0){
        g.strokeStyle=color;
        g.beginPath();g.arc(8,8,5.8,start+.25,start+Math.PI*.65);g.stroke();
      }
      return;
    }
    g.beginPath();g.strokeStyle=t().border;g.arc(8,8,5.8,0,angle);g.stroke();
    g.strokeStyle=color;
    if(fraction>0){
      const span=Math.max(.08,Math.min(1,fraction));
      g.beginPath();g.arc(8,8,5.8,start,start+angle*span);g.stroke();
    }
  }}/>;
}

type Tone="normal"|"active"|"waiting"|"failed"|"done";
export function StateLine(p:{title:string;detail?:string;icon?:string;tone?:Tone;id?:string}){
  const appear=reveal(135,2);
  const color=()=>p.tone==="failed"?t().danger:p.tone==="waiting"?t().warning:p.tone==="done"?t().success:p.tone==="active"?t().primary:t().muted;
  return <View testID={p.id} style={{...row,...appear(),gap:9,minHeight:28}}>
    <If when={p.tone==="active"&&!quiet()} else={<If when={p.icon} else={<View style={{width:7,height:7,borderRadius:radii.round,marginHorizontal:4,backgroundColor:color(),...motion(100)}}/>}>
      <Icon name={p.icon!} size={15} color={color()}/>
    </If>}><Spinner size="xs" accessibilityLabel={p.title}/></If>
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
