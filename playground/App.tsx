import { View, Text, Scroll, Image, computed, mount, signal, windowSize, reduceMotion, setColorScheme } from "nsh";
import { Window } from "nsh/desktop";
import { Input, Switch } from "nsh/base";
import { Segments } from "../ui/controls";
import { row, QuietMotion, muted, text, Button, Icon, IconButton, theme as t, dark } from "../ui/common";
import { mainTitleBar } from "../ui/windowBar";
import mark from "../assets/Legato.png";
import { Preview } from "./Preview";
import { scenario, scripted, stateNames, type Subject, type Scene, type State } from "./scenario";

const catalog = {
  palette: { title: "主题色", english: "Colors", icon:"layers", group:"基础视觉", source:"ui/common.tsx", hint:"对照不同外观下的底色、文字与状态色。" },
  button: { title: "按钮", english: "Button", icon:"square_pen", group:"基础控件", source:"ui/common.tsx", hint:"测试连接，观察等待、超时与重试时的反馈。" },
  copy: { title: "图标按钮", english: "IconButton", icon:"copy", group:"基础控件", source:"ui/common.tsx", hint:"点击复制图标查看反馈。模拟操作不会写入剪贴板。" },
  menu: { title:"菜单与浮层",english:"Menu",icon:"layers",group:"基础控件",source:"ui/navigationMenu.tsx",hint:"切换工作空间，进入排列方式。按两次 Esc 逐级返回。" },
  segments: { title:"分段与页签",english:"Segments",icon:"sliders_horizontal",group:"基础控件",source:"ui/controls.tsx",hint:"方向键预选强度，回车确认。页签跟随方向键切换，试试长文本。" },
  preview: { title:"提示与预览",english:"Tooltip & Preview",icon:"paperclip",group:"基础控件",source:"ui/controls.tsx",hint:"悬停查看提示，点击引用进入预览。试试移入卡片和版本失效。" },
  search: { title:"搜索面板",english:"Search",icon:"search",group:"基础控件",source:"ui/searchPanel.tsx",hint:"输入「兼容」，用方向键和回车打开结果。可模拟旧请求晚到或单次失败。" },
  compose: {title:"输入与容量",english:"Composer",icon:"paperclip",group:"任务交互",source:"ui/surfaces.tsx",hint:"切换容量，检查已知、临界、超限和未知的区别。输入后再切换，不发送任何信息。"},
  decisions: {title:"分项审批",english:"Inbox",icon:"inbox",group:"任务交互",source:"ui/surfaces.tsx",hint:"分别处理 A 与 B，查看每一条独立的回执。事件仅保存在本次预览。"},
  versions: {title:"工作流版本",english:"Workflow",icon:"workflow",group:"任务交互",source:"ui/surfaces.tsx",hint:"先查看影响，再模拟收到新版本。过期的预览不可应用。"},
  trail: {title:"执行轨迹",english:"Execution trail",icon:"activity",group:"执行与协作",source:"ui/runViews.tsx",hint:"展开某个步骤，核对实际执行者、开始和结束时间。"},
  tree: {title:"委派树",english:"Delegation tree",icon:"git_branch",group:"执行与协作",source:"ui/runViews.tsx",hint:"展开主持者名下的独立步骤。相同执行者的多次调用分别保留。"},
  time: {title:"运行时间线",english:"Timeline",icon:"timer",group:"执行与协作",source:"ui/runViews.tsx",hint:"每一行共享同一时间轴。没有开始时间的步骤保持排队。"},
  team: {title:"多执行者",english:"Parallel agents",icon:"layers",group:"执行与协作",source:"ui/patterns.tsx",hint:"切换单人、并行与同一执行者的多个实例。"},
  choice: {title:"用户决策",english:"Decision",icon:"circle_help",group:"执行与协作",source:"ui/patterns.tsx",hint:"选择方案并补充说明，模拟提交和过期。"},
  node: {title:"画布节点",english:"Workflow node",icon:"workflow",group:"工作区域",source:"ui/patterns.tsx",hint:"点选节点，核对等待、运行、失败和完成时的标识。"},
  output: {title:"命令与修改",english:"Terminal & diff",icon:"terminal",group:"工作区域",source:"ui/patterns.tsx",hint:"切换输出与修改，验证过长内容、失败和未确认结果。"},
  options: {title:"偏好与规则",english:"Settings",icon:"settings",group:"工作区域",source:"ui/patterns.tsx",hint:"切换自动化规则，比较正常与减少动效两种外观。"},
  type: {title:"排版与动效",english:"Typography",icon:"square_pen",group:"设计规范",source:"ui/design.ts",hint:"检验字号、图标与状态颜色，切换减少动效后再次操作。"},
  status: { title: "连接状态", english: "StatusMark", icon:"activity", group:"执行者", source:"ui/agentScore.tsx", hint:"在同一位置对照发现、检查、登录与就绪标记。" }
};
const entries = Object.keys(catalog) as Subject[];
const labels = Object.keys(stateNames) as State[];
const appearances = ["system","light","dark"] as const;

function Sidebar(p:{s:Scene}) {
  const query=signal("");
  const results=computed(()=>entries.filter(k=>(catalog[k].title+catalog[k].english+catalog[k].group)
    .toLowerCase().includes(query().trim().toLowerCase())));
  return <View style={{width:windowSize().width<980?174:204,backgroundColor:t().side,borderRightWidth:1,borderColor:t().line}}>
    <View style={{...row,height:58,justifyContent:"flex-end",paddingRight:14}}>
      <Text style={muted(11,550)}>0.19</Text>
    </View>
    <View style={{...row,gap:9,paddingHorizontal:16,marginTop:4,marginBottom:20}}>
      <Image src={mark} style={{width:32,height:32,objectFit:"contain"}}/>
      <View style={{gap:2}}>
        <Text style={text(16,650)}>Legato</Text>
        <Text style={muted(12,500)}>UI Gallery</Text>
      </View>
    </View>
    <View style={{...row,marginHorizontal:12,gap:6,height:33,paddingHorizontal:9,borderRadius:9,
      backgroundColor:t().hover,borderWidth:1,borderColor:"transparent"}} focusWithinStyle={{borderColor:t().blue}}>
      <Icon name="search" size={14}/>
      <Input testID="find" accessibilityLabel="搜索组件" placeholder="搜索组件" autoCorrect={false} value={query()}
        onChange={e=>query.set(e.value)} onSubmit={()=>{if(results().length)p.s.switchTo(results()[0])}}
        style={{...text(13),height:29,flex:1,borderWidth:0,backgroundColor:"transparent",padding:0,placeholderColor:t().muted}}/>
      <If when={query()}><IconButton id="clear" icon="x" label="清除搜索" action={()=>query.set("")} size={12}/></If>
    </View>
    <Scroll style={{flex:1}} contentStyle={{paddingHorizontal:10,paddingBottom:22}}>
      <Each of={results()} key={k=>k}>{(key,i)=>{
        const item=()=>catalog[key()];
        const selected=()=>p.s.subject()===key();
        return <View>
          <If when={i()===0||catalog[results()[i()-1]]?.group!==item().group}>
            <Text style={{...muted(12,530),marginTop:24,marginLeft:10,marginBottom:7}}>{item().group}</Text>
          </If>
          <View role="button" accessibilityLabel={item().title} accessibilityState={{selected:selected()}} testID={"nav-"+key()}
            onPress={()=>p.s.switchTo(key())}
            style={{...row,height:36,borderRadius:9,paddingHorizontal:10,gap:9,backgroundColor:selected()?t().selected:"transparent"}}
            hoverStyle={{backgroundColor:selected()?t().selected:t().hover}} focusVisibleStyle={{backgroundColor:t().faint}}>
            <Icon name={item().icon} size={16} color={selected()?t().blue:t().muted}/>
            <Text style={text(13,selected()?580:450)}>{item().title}</Text>
          </View>
        </View>;
      }}</Each>
      <If when={!results().length}><Text style={{...muted(),marginTop:23,textAlign:"center"}}>没有匹配的组件</Text></If>
    </Scroll>
    <View style={{...row,gap:7,padding:18}}>
      <Icon name="shield_check" size={14}/><Text style={muted(12)}>本地模拟</Text>
    </View>
  </View>;
}

function Choice(p:{ id:string; options:string[]; selected:number; change:(i:number)=>void }) {
  return <Segments compact id={p.id} label={p.id==="theme"?"外观":p.id==="width"?"容器宽度":"演示路径"}
    options={p.options} selected={p.selected} change={p.change}/>;
}

function Toggle(p:{ id:string; title:string; value:boolean; disabled?:boolean; set:(v:boolean)=>void }) {
  return <View style={{...row,height:34}}>
    <Text style={{...text(13,440,t().copy),flex:1}}>{p.title}</Text>
    <Switch testID={p.id} checked={p.value} disabled={p.disabled} onChange={e=>p.set(e.checked)}
      accessibilityLabel={p.title} trackStyle={{width:32,height:19,padding:2,borderRadius:12,
        alignItems:p.value?"flex-end":"flex-start",backgroundColor:p.value?t().blue:t().border}}
      thumbStyle={{width:15,height:15,borderRadius:8,backgroundColor:"#ffffff",boxShadow:"0 1px 2px #00000022"}}/>
  </View>;
}

function Events(p:{s:Scene}) {
  return <View style={{height:windowSize().height<680?123:161,borderTopWidth:1,borderColor:t().line,backgroundColor:t().paper}}>
    <View style={{...row,paddingHorizontal:18,height:38,gap:8}}>
      <Icon name="clock_3" size={14}/><Text style={text(13,540)}>操作记录</Text>
      <Text style={muted(12)}>{p.s.log().length}</Text>
      <View style={{flex:1}}/>
      <Text style={muted(11)}>最近的操作在上方</Text>
    </View>
    <Scroll testID="log" style={{flex:1}} contentStyle={{paddingHorizontal:18,paddingBottom:9}}>
      <Each of={p.s.log()} key={entry=>entry.id}>{entry=>
        <View style={{...row,gap:12,height:26}}>
          <Text style={{...muted(12),width:67}}>{(entry().time/1000).toFixed(2)} s</Text>
          <Text style={{...text(12,500,t().blue),width:46}}>{entry().source}</Text>
          <Text style={{...text(12,400,t().copy),flex:1,numberOfLines:1}}>{entry().value}</Text>
        </View>
      }</Each>
    </Scroll>
  </View>;
}

function Playground(){
  const s=scenario(), item=()=>catalog[s.subject()];
  const appearance=signal(0), width=signal(0), primary=signal(true), long=signal(false);
  const quieter=signal(false), compare=signal(false), focus=signal(false);
  const reduced=()=>reduceMotion()||quieter();
  const demo=()=>scripted(s.subject());
  const interactive=()=>!demo()&&s.subject()!=="palette";
  function reset(){
    primary.set(true); long.set(false); compare.set(false); quieter.set(false);
    s.slow.set(false); s.setPath("retry"); width.set(0);
  }
  return <View testID="playground-root" style={{flex:1,flexDirection:"row",backgroundColor:t().paper}}>
    <If when={!focus()}><Sidebar s={s}/></If>
    <View style={{flex:1,minWidth:0}}>
      <View style={{...row,height:58,borderBottomWidth:1,borderColor:t().line,paddingHorizontal:18,
        paddingLeft:focus()?102:18,gap:9}}>
        <Text style={muted(13)}>{item().group}</Text><Icon name="chevron_right" size={12}/>
        <Text style={text(14,570)}>{item().title}</Text><View style={{flex:1}}/>
        <View style={{width:166}}>
          <Choice id="theme" options={["系统","浅色","深色"]} selected={appearance()} change={i=>{
            appearance.set(i);setColorScheme(appearances[i]);s.record("外观",["跟随系统","浅色","深色"][i]);
          }}/>
        </View>
        <IconButton id="fullscreen" icon={focus()?"shrink":"expand"} label={focus()?"显示工具栏":"专注预览"} action={()=>focus.update(v=>!v)}/>
      </View>
      <View style={{flex:1,flexDirection:"row",minHeight:0}}>
        <View style={{flex:1,minWidth:0}}>
          <View style={{paddingHorizontal:22,paddingVertical:18,gap:6}}>
            <View style={{...row,gap:9}}>
              <Text style={text(20,610)}>{item().title}</Text>
              <Text style={muted(13,450)}>{item().english}</Text>
            </View>
            <Text style={{...muted(12),lineHeight:18}}>{item().hint}</Text>
          </View>
          <QuietMotion.Provider value={reduced()}><Preview scene={s} width={width()} long={long()} reduced={reduced()} primary={primary()} compare={compare()}/></QuietMotion.Provider>
          <If when={interactive()&&!focus()&&windowSize().height>=740}><Events s={s}/></If>
          <If when={demo()}>
            <View style={{...row,gap:8,paddingHorizontal:16,height:56,borderTopWidth:1,borderColor:t().line}}>
              <Text testID="phase" style={text(12,550,t().copy)}>{stateNames[s.state()]}</Text>
              <View style={{flex:1}}/>
              <IconButton id="reset" label="重置场景" icon="rotate_ccw" action={reset}/>
              <Button id="step" label="下一步" action={s.step}/>
              <Button id="replay" primary label={s.playing()?"暂停":"重放"} action={()=>s.playing()?s.stop():s.replay()}/>
            </View>
            <If when={!focus()}><Events s={s}/></If>
          </If>
        </View>
        <If when={!focus()}>
          <Scroll style={{width:windowSize().width<980?218:246,borderLeftWidth:1,borderColor:t().line}} contentStyle={{padding:18,gap:12}}>
            <Text style={text(14,570)}>预览设置</Text>
            <Text style={{...muted(),marginTop:5}}>容器宽度</Text>
            <Choice id="width" options={["自动","540","360"]} selected={[0,540,360].indexOf(width())}
              change={i=>{width.set([0,540,360][i]);s.record("宽度",width()?width()+" pt":"自动")}}/>
            <If when={interactive()}>
              <Toggle id="long" title="长文本" value={long()} set={long.set}/>
              <Toggle id="reduced" title="减少动态效果" disabled={reduceMotion()} value={reduced()} set={quieter.set}/>
              <Text style={{...muted(),lineHeight:19}}>直接操作预览中的控件。事件只记录在本次预览中。</Text>
            </If>
            <If when={demo()} else={<If when={!interactive()}><Text style={{...muted(),lineHeight:19}}>切换外观可直接查看主题的真实色值。</Text></If>}>
              <Text style={{...muted(),marginTop:5}}>演示路径</Text>
              <Choice id="path" options={["直接成功","失败后重试"]} selected={s.path()==="retry"?1:0} change={i=>s.setPath(i?"retry":"pass")}/>
              <Text style={{...muted(),marginTop:5}}>指定状态</Text>
              <View style={{gap:2}}>
                <Each of={labels}>{v=>
                  <View role="button" testID={"state-"+v()} accessibilityLabel={stateNames[v()]} accessibilityState={{selected:s.state()===v()}}
                    onPress={()=>s.simulate(v())} style={{...row,height:30,borderRadius:8,paddingHorizontal:9,backgroundColor:s.state()===v()?t().faint:"transparent"}}
                    hoverStyle={{backgroundColor:s.state()===v()?t().faint:t().hover}}>
                    <Text style={{...text(13,450,s.state()===v()?t().blue:t().copy),flex:1}}>{stateNames[v()]}</Text>
                    <If when={s.state()===v()}><Icon name="check" size={14} color={t().blue}/></If>
                  </View>
                }</Each>
              </View>
              <View style={{borderTopWidth:1,borderColor:t().line,paddingTop:9}}>
                <If when={s.subject()==="button"}><Toggle id="primary" title="主按钮" value={primary()} set={primary.set}/></If>
                <Toggle id="long" title="长文本" value={long()} set={long.set}/>
                <Toggle id="compare" title="对照初始状态" value={compare()} set={compare.set}/>
                <Toggle id="slow" title="延长模拟等待" value={s.slow()} set={s.slow.set}/>
                <Toggle id="reduced" title="减少动态效果" disabled={reduceMotion()} value={reduced()} set={quieter.set}/>
              </View>
            </If>
            <View style={{borderTopWidth:1,borderColor:t().line,paddingTop:14,gap:7}}>
              <Text style={muted(11,530)}>共用来源</Text>
              <Text style={text(12,450,t().copy)}>{item().source}</Text>
              <Text style={muted(11)}>{dark()?"深色外观":"浅色外观"} · {reduced()?"减少动态效果":"标准动效"}</Text>
            </View>
          </Scroll>
        </If>
      </View>
    </View>
  </View>;
}

mount(()=><Window id="main" title="Legato Gallery" titleBar={mainTitleBar}
  defaultSize={{width:1140,height:760}} minSize={{width:820,height:580}} defaultPosition="center">
  <Playground/>
</Window>);
