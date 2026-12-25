import {radii,actionLayout} from "./design";
import {Button as ActionButton,Spinner} from "nsh-longbridge";
import {View,Text,Overlay,Canvas,Scroll,signal,cleanup,windowSize,type JSX,type MouseEvent,type ViewRef} from "nsh";
import {row,center,Icon,text,muted,theme as t,dark,flyout,motion,quiet} from "./common";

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
      <Text style={{...text(22,600),letterSpacing:-.4,flexShrink:1}}>{p.title}</Text>
    </View>
    <If when={p.subtitle}><Text style={{...muted(13),lineHeight:20}}>{p.subtitle}</Text></If>
  </View>;
}

/** Uppercase / tracked section eyebrow label adhering to the 6-step optical type ramp. */
export function SectionEyebrow(p:{label?:string;title?:string;right?:JSX.Element|string}){
  return <View style={{...row,gap:8,alignItems:"center",marginBottom:6}}>
    <Text style={{...muted(11,600),letterSpacing:.3,flex:1}}>{p.label??p.title??""}</Text>
    <If when={p.right}>
      {typeof p.right==="string"?<Text style={muted(11,500)}>{p.right}</Text>:p.right!}
    </If>
  </View>;
}

/** macOS 27 Golden Gate grouped inset surface with crisp moonlight hairline and zero nested cages. */
export function InsetGroup(p:{title?:string;right?:JSX.Element|string;padding?:number;gap?:number;children:JSX.Element}){
  return <View style={{gap:0}}>
    <If when={p.title}><SectionEyebrow label={p.title!} right={p.right}/></If>
    <View style={{
      borderRadius:radii.sheet,borderWidth:1,borderColor:t().line,
      backgroundColor:t().raised,overflow:"hidden",
      padding:p.padding??0,gap:p.gap??0
    }}>
      {p.children}
    </View>
  </View>;
}

/** Compact tabular-nums pill for metrics (+48 −12, 200K, 42ms, Official, etc.). */
export function MetricPill(p:{label:string;icon?:string;tone?:"neutral"|"primary"|"success"|"warning"|"danger";mono?:boolean;monoFont?:boolean}){
  const color=()=>p.tone==="primary"?t().primary:p.tone==="success"?t().success:p.tone==="warning"?t().warning:p.tone==="danger"?t().danger:t().muted;
  const bg=()=>p.tone==="primary"?t().primarySubtle:p.tone==="success"?t().successSubtle:p.tone==="warning"?t().warningSubtle:p.tone==="danger"?t().dangerSubtle:t().fill;
  const useMono=()=>!!(p.mono||p.monoFont);
  return <View style={{...row,gap:4,paddingHorizontal:6,paddingVertical:2,borderRadius:radii.tag,backgroundColor:bg(),flexShrink:0}}>
    <If when={p.icon}><Icon name={p.icon!} size={11} color={color()}/></If>
    <Text style={{
      ...(useMono()?{fontFamily:"Menlo",fontSize:11}:{fontSize:11}),
      fontWeight:560,fontVariant:["tabular-nums"],color:color(),lineHeight:14
    }}>{p.label}</Text>
  </View>;
}

export type RiskTier="safe"|"info"|"write"|"high";
export type RiskLevel=RiskTier;
/** Four-level Commander Inbox risk badge enabling 0.4s triage without reading raw JSON. */
export function RiskBadge(p:{tier?:RiskTier;level?:RiskTier;label:string;icon?:string}){
  const tier=()=>p.tier??p.level??"info";
  const color=()=>tier()==="safe"?t().success:tier()==="info"?t().primary:tier()==="write"?t().warning:t().danger;
  const bg=()=>tier()==="safe"?t().successSubtle:tier()==="info"?t().primarySubtle:tier()==="write"?t().warningSubtle:t().dangerSubtle;
  const icon=()=>p.icon||(tier()==="safe"?"shield_check":tier()==="info"?"circle_help":tier()==="write"?"file_diff":"circle_alert");
  return <View style={{...row,gap:4,paddingHorizontal:7,paddingVertical:2.5,borderRadius:radii.round,backgroundColor:bg(),flexShrink:0}}>
    <Icon name={icon()} size={11} color={color()}/>
    <Text style={{fontSize:11,fontWeight:580,color:color(),lineHeight:14}}>{p.label}</Text>
  </View>;
}

/** Crisp hairline Token Budget Bar for Rules & Memory context transparency. */
export function TokenBudgetBar(p:{used:number;limit:number;label:string;meta?:string;detail?:string}){
  const ratio=()=>p.limit>0?Math.min(1,Math.max(0,p.used/p.limit)):0;
  const barColor=()=>ratio()>0.9?t().danger:ratio()>0.7?t().warning:t().primary;
  const metaText=()=>p.meta??p.detail;
  return <View style={{gap:6}}>
    <View style={{...row,gap:8,alignItems:"center"}}>
      <Text style={{...text(12,540,t().ink),flex:1}}>{p.label}</Text>
      <If when={metaText()}>
        <Text style={{fontFamily:"Menlo",fontSize:11,fontVariant:["tabular-nums"],color:t().muted}}>{metaText()!}</Text>
      </If>
    </View>
    <View style={{height:4,borderRadius:radii.round,backgroundColor:t().fill,overflow:"hidden"}}>
      <View style={{height:4,borderRadius:radii.round,backgroundColor:barColor(),width:`${Math.max(ratio()>0?3:0,Math.round(ratio()*100))}%`}}/>
    </View>
  </View>;
}

export type ToastAction={id?:string;label:string;onPress:()=>void};
export type ToastTone="warn"|"ok"|"info";

export function StudioToast(p:{
  id?:string;
  tone?:ToastTone;
  title:string;
  detail?:string;
  actions?:ToastAction[];
  onDismiss?:()=>void;
}){
  const appear=reveal(170,-6);
  const dotColor=()=>p.tone==="ok"?t().toastDotOk:p.tone==="info"?t().toastDotInfo:t().toastDotWarn;
  const maxWidth=()=>Math.min(352,Math.max(248,windowSize().width-36));
  return <View testID={p.id||"studio-toast"} role="status"
    style={{
      minWidth:268,maxWidth:maxWidth(),
      borderRadius:14,borderWidth:1,borderColor:t().toastBorder,
      backgroundColor:t().toastBgEnd,
      boxShadow:t().toastShadow,
      ...appear()
    }}>
    <View style={{width:"100%",borderRadius:13,overflow:"hidden",position:"relative"}}>
      <Canvas style={{position:"absolute",top:0,left:0,right:0,bottom:0,pointerEvents:"none"}} draw={(g,{width:w,height:h})=>{
        if(w<=0||h<=0)return;
        const grad=g.createLinearGradient(0,0,w,h);
        grad.addColorStop(0,t().toastBgStart);
        grad.addColorStop(1,t().toastBgEnd);
        g.fillStyle=grad;
        g.fillRect(0,0,w,h);
        g.fillStyle=t().toastRim;
        g.fillRect(0,0,w,1);
      }}/>
      <View style={{...row,paddingLeft:14,paddingRight:10,paddingVertical:11,gap:10,alignItems:"center"}}>
        <View style={{
          width:6,height:6,borderRadius:radii.round,flexShrink:0,
          backgroundColor:dotColor(),
          boxShadow:`0 0 0 3px ${dotColor().slice(0,7)}33`
        }}/>
        <View style={{flex:1,minWidth:0,gap:2}}>
          <Text style={{fontSize:13,fontWeight:540,color:t().toastFg,lineHeight:17.5,numberOfLines:1}} tooltip={p.title}>{p.title}</Text>
          <If when={p.detail}>
            <Text style={{fontSize:12,fontWeight:420,color:t().toastMuted,lineHeight:16.5,numberOfLines:2}} tooltip={p.detail}>{p.detail}</Text>
          </If>
        </View>
        <If when={p.actions?.length}>
          <View style={{...row,gap:5,flexShrink:0}}>
            <Each of={p.actions||[]} key={a=>a.id||a.label}>{a=>
              <ActionButton variant="ghost" size="sm" testID={a().id} onPress={a().onPress}
                style={[actionLayout.row,{...center,minHeight:0,height:27,paddingHorizontal:10,borderRadius:7.5,backgroundColor:t().toastBtnBg,...motion(100)}]}
                hoverStyle={{backgroundColor:t().toastBtnHover}}>
                <Text style={{fontSize:12,fontWeight:520,color:t().toastFg,lineHeight:15}}>{a().label}</Text>
              </ActionButton>
            }</Each>
          </View>
        </If>
        <If when={p.onDismiss}>
          <ActionButton variant="ghost" size="sm" iconOnly testID="toast-dismiss" accessibilityLabel="关闭提示" onPress={()=>p.onDismiss?.()}
            style={[actionLayout.square,{...center,minHeight:0,width:22,height:22,borderRadius:6,...motion(100)}]}
            hoverStyle={{backgroundColor:t().toastBtnBg}}>
            <Icon name="x" size={12} color={t().toastMuted}/>
          </ActionButton>
        </If>
      </View>
    </View>
  </View>;
}
