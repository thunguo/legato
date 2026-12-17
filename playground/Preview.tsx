import { View, Text, Scroll, Canvas, signal } from "nsh";
import { Button, Icon, IconButton, row, center, text, muted, theme as t, dark } from "../ui/common";
import { StatusMark } from "../ui/agentScore";
import {Specimens,isSpecimen} from "./Specimens";
import { ControlSamples } from "./ControlSamples";
import { scripted, descriptions, type Scene, type State } from "./scenario";

const swatches = [
  ["paper", "主界面"], ["raised", "浮层"], ["fill", "控件"],
  ["ink", "标题"], ["copy", "正文"], ["muted", "辅助"],
  ["blue", "强调"], ["green", "完成"], ["orange", "等待"]
] as const;

function Palette() {
  return <Scroll style={{ width: "100%", flex: 1 }} contentStyle={{ flexGrow: 1, ...center, padding: 18 }}>
    <View style={{ width: "100%", maxWidth: 452, gap: 10 }}>
      <Each of={[0, 3, 6]}>{start =>
        <View style={{ ...row, gap: 10 }}>
          <Each of={swatches.slice(start(), start() + 3)}>{swatch =>
            <View style={{ flex: 1, gap: 3, padding: 8, borderRadius: 12, backgroundColor: t().raised, borderWidth: 1, borderColor: t().line }}>
              <View style={{ height: 44, borderRadius: 7, borderColor: t().line, borderWidth: 1, backgroundColor: t()[swatch()[0]] }}/>
              <Text style={{ ...text(12, 520), marginTop: 4 }}>{swatch()[1]}</Text>
              <Text testID={"color-" + swatch()[0]} style={muted(11)}>{t()[swatch()[0]].toUpperCase()}</Text>
            </View>
          }</Each>
        </View>
      }</Each>
    </View>
  </Scroll>;
}

const marks: Record<State, string> = { idle:"found", busy:"checking", failed:"login", done:"ready", disabled:"missing" };
const tones = { idle:"muted", busy:"blue", failed:"orange", done:"green", disabled:"muted" } as const;

function Example(p:{ scene:Scene; reduced:boolean; primary:boolean; long:boolean; baseline?:boolean }) {
  const s = p.scene;
  const state = () => p.baseline ? "idle" : s.state();
  const tone = () => t()[tones[state()]];
  const busy = () => state() === "busy";
  const copy = () => s.subject() === "copy";
  const name = () => copy() ? (p.long ? "pnpm run test --filter compatibility" : "pnpm run test") :
    (p.long ? "Codex · 旧版客户端兼容性审查" : "Codex");
  const buttonText = () => ({idle:"测试连接", busy:"测试中…", failed:"重新测试", done:"再次测试", disabled:"测试连接"}[state()]);
  const info = () => {
    const key = s.subject();
    return scripted(key) ? descriptions[key][state()] : "";
  };
  return <View style={{width:"100%", maxWidth:460, gap:9}}>
    <If when={p.baseline}><Text style={muted(12,500)}>初始状态</Text></If>
    <View testID={p.baseline?"baseline":"sample"} accessibilityElementsHidden={p.baseline} style={{...row, pointerEvents:p.baseline?"none":"auto", gap:12, padding:18, borderRadius:17, backgroundColor:t().raised,
      borderWidth:1, borderColor:t().line, boxShadow:t().shadow}}>
      <View style={{...center,width:40,height:40,borderRadius:12,backgroundColor:copy()?t().fill:"#ffffff",borderColor:t().line,borderWidth:1}}>
        <Icon name={copy()?"terminal":"codex"} size={copy()?21:28}/>
      </View>
      <View style={{flex:1,minWidth:0,gap:5}}>
        <Text tooltip={name()} style={{...text(15,580),numberOfLines:1}}>{name()}</Text>
        <View style={{...row,gap:5}}>
          <If when={s.subject()==="status" && !(p.reduced && busy())} else={
            <View style={{width:6,height:6,borderRadius:3,backgroundColor:tone(),transitionProperty:"backgroundColor",transitionDuration:p.reduced?0:160}}/>
          }><StatusMark kind={marks[state()]}/></If>
          <Text testID={p.baseline?"baseline-text":"sample-text"} style={{...text(12,450,tone()),numberOfLines:1}}>{info()}</Text>
        </View>
      </View>
      <If when={s.subject()==="button"}>
        <Button id={p.baseline?"initial-action":"preview-action"} label={buttonText()} primary={p.primary}
          busy={busy()} disabled={state()==="disabled"} reason={state()==="disabled"?info():undefined} icon={state()==="done"?"check":"rotate_ccw"} action={()=>{if(!p.baseline)s.act()}}/>
      </If>
      <If when={copy()}>
        <IconButton id={p.baseline?"initial-action":"preview-action"} icon={state()==="done"?"check":"copy"}
          busy={busy()} disabled={state()==="disabled"} reason={state()==="disabled"?info():undefined}
          label={state()==="failed"?"重试复制":"复制命令"} color={tone()} action={()=>{if(!p.baseline)s.act()}}/>
      </If>
    </View>
  </View>;
}

export function Preview(p:{scene:Scene; primary:boolean; long:boolean; reduced:boolean; compare:boolean; width:number}){
  const s=p.scene;
  const measured=signal(0);
  return <View style={{flex:1,minHeight:0,alignItems:"center",justifyContent:"center",backgroundColor:dark()?"#18191d":"#f7f8fb"}}>
    <Canvas style={{position:"absolute",top:0,bottom:0,left:0,right:0,pointerEvents:"none"}} draw={(g,size)=>{
      g.fillStyle=dark()?"#ffffff13":"#24326118";
      for(let y=10;y<size.height;y+=20)for(let x=10;x<size.width;x+=20)g.fillRect(x,y,1.25,1.25);
    }}/>
    <View testID="stage" onLayout={e=>measured.set(Math.round(e.bounds.size.width))}
      style={{width:"100%",maxWidth:p.width||undefined,flex:1,alignItems:"center",justifyContent:"center",
        borderColor:t().line,borderLeftWidth:p.width?1:0,borderRightWidth:p.width?1:0}}>
      <If when={scripted(s.subject())} else={
        <If when={isSpecimen(s.subject())} else={<If when={s.subject()==="palette"} else={<ControlSamples scene={s} long={p.long}/>}><Palette/></If>}>
          <Each of={[s.subject()]} key={v=>v}>{k=><Specimens scene={s} kind={k()} long={p.long}/>}</Each>
        </If>
      }>
        <View style={{...center,width:"100%",paddingHorizontal:18,gap:18}}>
          <If when={p.compare}><Example scene={s} reduced={true} long={p.long} primary={p.primary} baseline/></If>
          <View style={{width:"100%",maxWidth:460,gap:9}}>
            <If when={p.compare}><Text style={muted(12,500)}>当前状态</Text></If>
            <Example scene={s} reduced={p.reduced} long={p.long} primary={p.primary}/>
          </View>
          <View style={{...row,gap:5}}>
            <Each of={s.steps()} key="index">{(value,i)=>
              <View style={{height:4,width:30,borderRadius:2,backgroundColor:t().border,overflow:"hidden"}}>
                <View style={{width:30,height:4,borderRadius:2,backgroundColor:i()===s.index()?t()[tones[s.state()]]:t().blue,
                  transform:[{translateX:i()<=s.index()?0:-30}],transitionDuration:p.reduced?0:170,transitionProperty:"transform"}}/>
              </View>
            }</Each>
          </View>
        </View>
      </If>
    </View>
    <Text testID="measured-width" style={{...muted(11),position:"absolute",bottom:12,right:14}}>{measured()} pt</Text>
  </View>
}
