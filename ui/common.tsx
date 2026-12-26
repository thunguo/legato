import { LayoutAnimation, type ViewRef, View, Text, Image, context, reduceMotion, type PressEvent } from "nsh";
import { Button as Control, Icon as Glyph, type IconName as GlyphName, Tooltip, Kbd, Empty as Blank, EmptyHeader, EmptyMedia, EmptyTitle, EmptyDescription } from "nsh-longbridge";
import { icons, type IconName } from "./icons";
import { fontPx, sz } from "./zoom.ts";

export {dark,theme,design} from "./design";
import { dark, theme, design } from "./design";
export const flyout=(width=292)=>({
  padding:sz(design.space.tight),borderRadius:sz(design.radius.field),width:sz(width),borderColor:theme().border,borderWidth:1,backgroundColor:theme().raised,
  boxShadow:theme().floatShadow
});
export const row = {flexDirection:"row",alignItems:"center"} as const;
export const center = {alignItems:"center",justifyContent:"center"} as const;
export const column = {width:"100%",maxWidth:design.reading,alignSelf:"center"} as const;
export const tabular = {fontVariant:["tabular-nums"] as ("tabular-nums")[]};
export const text = (size:number=design.type.body,weight=400,color=theme().ink) => ({fontSize:fontPx(size),fontWeight:weight,color});
export const muted = (size=12,weight=400) => text(size,weight,theme().muted);
export const mono = (size=12,weight=400,color=theme().ink) => ({fontFamily:"Menlo",fontSize:fontPx(size),fontWeight:weight,fontVariant:["tabular-nums"] as ("tabular-nums")[],lineHeight:sz(size<=11?16:18),color});

export function singleLine(value?:string){
  return (value||"").replace(/\s+/g," ").trim();
}

// Prefer the library glyphs. The packaged SVGs supply missing symbols,
// brand marks and pixel sizes outside the library's control scale.
const glyphs:Partial<Record<IconName,GlyphName>>={
  plus:"plus",x:"x",check:"check",archive:"archive",folder:"folder",copy:"copy",
  ellipsis:"ellipsis",search:"search",settings:"settings",activity:"activity",
  arrow_right:"arrow-right",chevron_left:"chevron-left",chevron_right:"chevron-right",chevron_down:"chevron-down"
};
const marks:Record<string,string>={pi:"π"};
export function Icon(p:{name:string;size?:number;color?:string}) {
  const brand=()=>["codex","claude","deepseek","dsh","antigravity","agy"].includes(p.name);
  const size=()=>p.size??16;
  const scaled=()=>sz(size());
  const glyph=()=>Object.prototype.hasOwnProperty.call(glyphs,p.name)?glyphs[p.name as IconName]:undefined;
  // In dark mode Longbridge's text-primary-foreground (#141926) differs from button-default-foreground (#ffffff),
  // so route contrast icons on dark primary buttons through the SVG tint path to preserve 5.66:1 AA contrast.
  const supported=()=>[12,14,16].includes(size())&&(!p.color||[theme().primary,theme().ink,theme().muted,theme().success,theme().warning,theme().danger,...(dark()?[]:[theme().contrast])].includes(p.color));
  const resolvedSrc=()=>p.name==="dsh"?icons.deepseek:p.name==="agy"?icons.antigravity:Object.prototype.hasOwnProperty.call(icons,p.name)?icons[p.name as IconName]:p.name==="auto"?icons.git_branch:icons.layers;
  return <If when={glyph()&&supported()} else={
  <If when={marks[p.name]} else={<Image src={resolvedSrc()} fadeDuration={0}
    style={{width:scaled(),height:scaled(),flexShrink:0,objectFit:"contain",
      tintColor:brand()?undefined:["kimi","opencode"].includes(p.name)?theme().ink:p.color??theme().muted}}/>}>
    <View style={{...center,width:scaled(),height:scaled(),borderRadius:scaled()*0.28,borderWidth:1,borderColor:theme().border,backgroundColor:theme().fill}}>
      <Text style={text(Math.round(size()*0.66),650,p.color??theme().copy)}>{marks[p.name]}</Text>
    </View>
  </If>}>
    <Glyph name={glyph()!} size={size()===12?"xs":size()===14?"sm":"md"}
      class={!p.color||p.color===theme().muted?"text-muted-foreground":p.color===theme().contrast?"text-primary-foreground":
        p.color===theme().success?"text-success":p.color===theme().warning?"text-warning":
        p.color===theme().danger?"text-destructive":p.color===theme().primary?"text-primary":"text-foreground"}/>
  </If>;
}
// A host may opt out of movement, but cannot override the system preference.
export const QuietMotion=context(false);
export const quiet=()=>reduceMotion()||QuietMotion();
export const motion=(ms:number,property="backgroundColor")=>({
  transitionDuration:quiet()?0:ms,transitionProperty:property,
  transitionTimingFunction:design.motion.ease
});
// Removal is immediate for input and focus. Only the outgoing pixels fade.
export function fadeOut(ms=95){
  if(!quiet())LayoutAnimation.configureNext({duration:ms,delete:{type:"easeOut",property:"opacity"}});
}
// Move a specific frame without animating the streaming list in the same commit.
export function reflow(ref:ViewRef|undefined,duration=160){
  if(!quiet())ref?.animateLayout({type:"bezier",duration,bezier:[.23,1,.32,1]});
}
export const ring=(inside=false)=>({outlineColor:theme().ring,outlineWidth:2,outlineOffset:inside?-2:2});
export function Hint(p:{label:string;shortcut?:string}){
  return <Tooltip>{p.label}<If when={p.shortcut}><Kbd>{p.shortcut!}</Kbd></If></Tooltip>;
}

// A single press cannot submit and then cancel when a running job replaces the action.
export function singleAction(run:()=>void){
  return {onPress:(e:PressEvent)=>{if(e.clickCount<=1)run()}};
}

type Action={id?:string;label:string;action:()=>void;disabled?:boolean;busy?:boolean;reason?:string;shortcut?:string};
export function IconButton(p:Action & {icon:IconName;size?:number;color?:string;confirmed?:boolean}) {
  return <Control testID={p.id} variant="ghost" size="md" iconOnly selected={!!p.confirmed}
    accessibilityLabel={p.label} accessibilityHint={p.reason||p.shortcut}
    disabled={!!p.disabled} loading={!!p.busy} onPress={()=>p.action()}
    tooltip={<Hint label={p.reason||p.label} shortcut={p.shortcut}/>}>
    <Icon name={p.icon} size={p.size??16} color={p.confirmed?theme().success:p.color}/>
  </Control>;
}
export function Button(p:Action & {icon?:string;primary?:boolean;danger?:boolean}) {
  return <Control testID={p.id} size="md" variant={p.danger?"destructive":p.primary?"default":"outline"}
    accessibilityLabel={p.label} accessibilityHint={p.reason||p.shortcut}
    disabled={!!p.disabled} loading={!!p.busy} onPress={()=>p.action()}
    tooltip={p.reason||p.shortcut?<Hint label={p.reason||p.label} shortcut={p.shortcut}/>:undefined}>
    <If when={p.icon&&!p.busy}><Icon name={p.icon!} size={16} color={p.danger?theme().destructiveText:p.primary?theme().contrast:theme().ink}/></If>
    {p.label}
  </Control>;
}

export function Empty(p:{icon:IconName;title:string;detail:string}) {
  return <Blank style={{flex:1}}>
    <EmptyHeader>
      <EmptyMedia variant="icon"><Icon name={p.icon} size={20}/></EmptyMedia>
      <EmptyTitle>{p.title}</EmptyTitle>
      <EmptyDescription>{p.detail}</EmptyDescription>
    </EmptyHeader>
  </Blank>;
}
