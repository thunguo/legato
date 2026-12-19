import {radii} from "./design";
import {Spinner} from "nsh-longbridge";
import {View,Text,Overlay,Canvas,Scroll,signal,cleanup,windowSize,type JSX,type MouseEvent,type ViewRef} from "nsh";
import {row,Icon,text,muted,theme as t,dark,flyout,motion,quiet} from "./common";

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

export type WhisperBadge={label:string;color:string;bg?:string};

export function WhisperTip(p:{title:string;detail?:string;meta?:string;badge?:WhisperBadge;compact?:boolean;align?:"start"|"center"|"end";placement?:"top"|"bottom";offset?:number;disabled?:boolean;children:JSX.Element}){
  const open=signal(false),ready=signal(false);
  let anchor!:ViewRef,timer:number|undefined,frame:number|undefined;
  const hide=()=>{
    clearTimeout(timer);
    if(frame!==undefined)cancelAnimationFrame(frame);
    open.set(false);ready.set(false);
  };
  const show=()=>{
    if(p.disabled)return;
    clearTimeout(timer);
    timer=setTimeout(()=>{
      open.set(true);
      frame=requestAnimationFrame(()=>ready.set(true));
    },65);
  };
  cleanup(hide);
  const above=()=>(p.placement||"top")==="top";
  const boxWidth=()=>p.detail||p.meta?Math.min(p.compact?232:264,windowSize().width-28):undefined;
  const badgeBg=(b:WhisperBadge)=>b.bg||(b.color.slice(0,7)+(dark()?"26":"18"));
  return <View ref={v=>anchor=v} onMouseEnter={show} onMouseLeave={hide} style={{...row,flexShrink:1}}>
    {p.children}
    <If when={open()&&!p.disabled}>
      <Overlay anchor={anchor} placement={p.placement||"top"} align={p.align||"center"} offset={p.offset??9} margin={12}
        focusable={false} style={{pointerEvents:"none",width:boxWidth()}}>
        <View class="whitespace-normal" macos={{backdrop:{material:"popover",blending:"withinWindow"}}}
          style={{
            width:boxWidth(),paddingHorizontal:11,paddingVertical:p.compact?6.5:8,
            borderRadius:10,borderWidth:1,borderColor:t().line,overflow:"hidden",
            backgroundColor:dark()?t().raised+"ec":t().raised+"f5",
            backdropFilter:"blur(18px)",
            boxShadow:t().floatShadow,
            opacity:ready()||quiet()?1:0,
            transform:[{translateY:ready()||quiet()?0:(above()?3:-3)}],
            ...motion(110,"opacity, transform")
          }}>
          <View style={{...row,gap:6,flexWrap:"wrap"}}>
            <Text class="whitespace-normal" style={{...text(p.badge?12:11.5,p.badge?600:540,t().ink),lineHeight:16,flexShrink:1}}>{p.title}</Text>
            <If when={p.badge}>{b=>
              <View style={{paddingHorizontal:5.5,paddingVertical:1.5,borderRadius:4.5,backgroundColor:badgeBg(b()),flexShrink:0}}>
                <Text style={{fontFamily:"Menlo",fontSize:9.5,fontWeight:600,color:b().color,lineHeight:12}}>{b().label}</Text>
              </View>
            }</If>
          </View>
          <If when={p.detail}>
            <Text class="whitespace-normal" style={{...muted(11.5,420),lineHeight:16.5,marginTop:3,flexShrink:1}}>{p.detail}</Text>
          </If>
          <If when={p.meta}>
            <Text class="whitespace-normal" style={{fontFamily:"Menlo",fontSize:10.5,fontWeight:450,color:t().muted,lineHeight:15,marginTop:3,flexShrink:1}}>{p.meta}</Text>
          </If>
        </View>
      </Overlay>
    </If>
  </View>;
}

export function CapacityRing(p:{total:number;limit:number;unknown:boolean;highlight?:boolean}){
  return <Canvas style={{width:14,height:14,flexShrink:0}} draw={g=>{
    const fraction=p.limit?p.total/p.limit:0,angle=Math.PI*2,start=-Math.PI/2;
    g.lineWidth=1.65;g.lineCap="round";
    const color=fraction>1?t().danger:fraction>=.85?t().warning:t().primary;
    g.beginPath();g.strokeStyle=t().border;g.arc(7,7,5.4,0,angle);g.stroke();
    const span=p.limit
      ?(fraction>0?Math.max(.06,Math.min(1,fraction)):0)
      :(p.total>0?.08:p.highlight?.16:0);
    if(span>0){
      g.beginPath();g.strokeStyle=color;g.arc(7,7,5.4,start,start+angle*span);g.stroke();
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
