import {Input} from "nsh/base";
import {CapacityRing,composerSurface,PageHeading,StateLine} from "../ui/surfaces";
import {View,Text,Overlay,signal,computed,cleanup,windowSize,type ViewRef} from "nsh";
import {Icon,Button,IconButton,theme as t,muted,text,row,center,ring,motion} from "../ui/common";
import {Segments,ObjectPreview} from "../ui/controls";
import {menuTrigger,NavigationMenu} from "../ui/navigationMenu";
import {lookup,SearchPanel,type SearchItem} from "../ui/searchPanel";
import type {Scene} from "./scenario";

type Props={scene:Scene;long:boolean};
const surface=()=>({width:"100%" as const,maxWidth:428,padding:18,borderRadius:16,gap:16,
  backgroundColor:t().raised,borderColor:t().line,borderWidth:1,boxShadow:t().shadow});

function MenuSample(p:Props & {id:string;corner?:boolean}){
  const menu=menuTrigger(),value=signal(0),sort=signal("最近使用");
  const names=()=>["我的工作空间",p.long?"Legato · 国际化与旧版桌面客户端兼容性验证":"Legato 设计组","个人研究"];
  const select=(index:number)=>{value.set(index);p.scene.record("切换",names()[index])};
  return <View style={{maxWidth:"100%",alignItems:"center"}}>
    <View role="button" ref={menu.ref} testID={p.id} accessibilityLabel="切换工作空间"
      accessibilityState={{expanded:menu.open(),hasPopup:true}}
      onPress={menu.toggle} focusVisibleStyle={ring()} hoverStyle={{backgroundColor:t().hover}}
      style={{...row,gap:10,maxWidth:"100%",height:36,borderRadius:10,paddingHorizontal:12,
        backgroundColor:menu.open()?t().faint:t().raised,borderWidth:1,borderColor:t().border,...motion(100)}}>
      <Icon name="layers" size={16} color={t().copy}/>
      <If when={!p.corner}><Text style={{...text(13,530),flexShrink:1,numberOfLines:1}}>{names()[value()]}</Text>
        <Icon name="chevron_down" size={13}/></If>
    </View>
    <If when={menu.open()}>
      <NavigationMenu trigger={menu} title="工作空间" width={277} items={[
        ...names().map((name,i)=>({id:"place-"+i,label:name,icon:i===1?"folder":"layers",selected:value()===i,
          detail:["本机 · 3 个项目","团队共享 · 2 个项目","独立会话"][i],action:()=>select(i)})),
        {id:"order",label:"排列方式",hint:sort(),divider:true,icon:"sliders_horizontal",
          children:["最近使用","名称","创建时间"].map((label,i)=>({id:"sort-"+i,label,selected:sort()===label,
            action:()=>{sort.set(label);p.scene.record("排列",label)}}))}
      ]} footer={{id:"manage",label:"管理工作空间",icon:"settings_2",action:()=>p.scene.record("打开","管理工作空间")}}/>
    </If>
  </View>;
}

function Menus(p:Props){
  const corners=signal(false);
  return <View style={{...center,gap:21,width:"100%"}}>
    <MenuSample id="sample-menu" scene={p.scene} long={p.long}/>
    <Button label="检查窗口四角" id="corners" icon="expand" action={()=>corners.set(true)}/>
    <If when={corners()}>
      <Overlay style={{...center,position:"absolute",top:0,bottom:0,left:0,right:0,backgroundColor:t().paper}}
        onCancel={()=>corners.set(false)}>
        <Each of={[0,1,2,3]}>{i=>
          <View style={{position:"absolute",left:i()%2===0?14:undefined,right:i()%2?14:undefined,
            top:i()<2?46:undefined,bottom:i()>=2?14:undefined}}>
            <MenuSample id={"corner-"+i()} scene={p.scene} long={p.long} corner/>
          </View>
        }</Each>
        <View style={{...center,gap:12}}>
          <Text style={text(15,550)}>依次打开四角的工作空间菜单</Text>
          <Button label="结束检查" id="exit-corners" action={()=>corners.set(false)}/>
        </View>
      </Overlay>
    </If>
  </View>;
}

function Strips(p:Props){
  const selected=signal(1),page=signal(0);
  const names=()=>p.long?["自动选择","更快响应","平衡速度与质量","高强度推理","最高可用强度"]:["自动","低","中","高","极高"];
  const titles=["概览","文件变更","检查记录"];
  return <View style={surface()}>
    <View style={{gap:8}}>
      <View style={row}><Text style={{...text(13,530),flex:1}}>推理强度</Text>
        <Text testID="effort-value" style={muted()}>{names()[selected()]}</Text></View>
      <Segments id="effort" label="推理强度" options={names()} selected={selected()}
        change={i=>{selected.set(i);p.scene.record("强度",names()[i])}}/>
    </View>
    <View style={{borderTopWidth:1,borderColor:t().line,paddingTop:14,gap:12}}>
      <Segments id="tabs" label="审查结果" tabs options={titles} selected={page()}
        change={i=>{page.set(i);p.scene.record("页签",titles[i])}}/>
      <View role="tabpanel" style={{...row,gap:7,paddingHorizontal:4}}>
        <Icon name={["shield_check","file_diff","check"][page()]} size={15} color={t().green}/>
        <Text style={text(13,450,t().copy)}>{["已完成兼容性审查","2 个文件有变更","8 项检查全部通过"][page()]}</Text>
      </View>
    </View>
  </View>;
}

function Reference(p:Props){
  const missing=signal(false);
  return <View style={surface()}>
    <View style={{...row,gap:7}}>
      <Text style={{...text(14,550),flex:1}}>本轮引用</Text>
      <IconButton id="tip-copy" icon="copy" label="复制引用" shortcut="⌘C" action={()=>p.scene.record("模拟","复制引用")}/>
      <IconButton id="tip-pin" icon="paperclip" label="固定引用" action={()=>p.scene.record("模拟","固定引用")}/>
    </View>
    <View style={{alignItems:"flex-start"}}>
      <ObjectPreview id="reference" title={p.long?"docs/desktop/compatibility/旧版客户端兼容性约定.md":"兼容性约定.md"}
        source="Legato · 项目文档" version="第 3 版"
        excerpt={missing()?undefined:"新版本仍需兼容旧版客户端。保留已有字段，新增字段使用可选类型，并补充一组回归测试。"}
        action={()=>p.scene.record("预览",missing()?"查看来源":"查看原文")}/>
    </View>
    <View style={{...row,justifyContent:"flex-end",paddingTop:12,borderTopWidth:1,borderColor:t().line}}>
      <Button id="missing" label={missing()?"恢复版本":"模拟版本失效"} action={()=>missing.update(v=>!v)}/>
    </View>
  </View>;
}

function Search(p:Props){
  const query=signal(""),opened=signal(false),fail=signal(false);
  const room=()=>Math.max(240,Math.min(424,windowSize().height-(windowSize().height<680?334:376)));
  let anchor:ViewRef|undefined,slow=false,live=true,nextQuery=0;
  const timers=new Set<number>();
  cleanup(()=>{live=false;for(const timer of timers)clearTimeout(timer)});
  const log=(v:string)=>p.scene.record("搜索",v);
  const remote=lookup<SearchItem>(()=>opened()?query():"",q=>new Promise((resolve,reject)=>{
    const rejectThis=fail(),late=slow;slow=false;
    const timer=setTimeout(()=>{
      timers.delete(timer);
      if(!live)return;
      if(rejectThis){fail.set(false);reject();return}
      const label=late?"之前的查询":"匹配的消息";
      log(label+" · "+q+" 返回");
      resolve("兼容 审查 工作流".includes(q)?[{id:"message-"+q,title:label+" · "+q,kind:"消息",
        detail:"保留旧客户端支持，并补充一组回归测试。",run:()=>log("打开消息")}]:[]);
    },late?1100:190);
    timers.add(timer);
  }),80);
  const items=computed(()=>{
    const data=[
      ["会话","本周发布清单","Legato"],["会话","兼容性审查","Legato"],["会话","工作流画布","Playground"],
      ["项目","Legato","/Demo/Legato"],["文件",p.long?"旧版客户端兼容性验证与测试记录.md":"兼容性约定.md","docs/desktop/compatibility"]
    ];
    const q=query().trim().toLowerCase();
    return data.map<SearchItem>(([kind,title,path],i)=>({id:"local-"+i,kind,title,path,run:()=>log("打开 "+title)}))
      .filter(v=>(v.title+" "+v.path).toLowerCase().includes(q)).concat(remote.values());
  });
  function close(){
    clearTimeout(nextQuery);timers.delete(nextQuery);
    opened.set(false);slow=false;fail.set(false);query.set("");requestAnimationFrame(()=>{if(live&&!opened())anchor?.focus()});
  }
  function race(){
    slow=true;opened.set(true);query.set("审查");
    nextQuery=setTimeout(()=>{timers.delete(nextQuery);if(opened()&&query()==="审查")query.set("兼容")},155);
    timers.add(nextQuery);
  }
  return <View style={{width:"100%",height:opened()?room():undefined,alignItems:"center",gap:18}}>
    <If when={opened()} else={
      <View style={{...center,gap:16}}>
        <View role="button" ref={v=>anchor=v} testID="start-search" onPress={()=>opened.set(true)}
          focusVisibleStyle={ring()} hoverStyle={{backgroundColor:t().fill}}
          style={{...row,width:278,height:43,gap:9,paddingHorizontal:13,borderRadius:12,backgroundColor:t().raised,
            borderWidth:1,borderColor:t().border,boxShadow:t().shadow}}>
          <Icon name="search" size={16}/><Text style={{...muted(13),flex:1}}>搜索会话、项目或消息</Text><Text style={muted()}>↵</Text>
        </View>
        <View style={{...row,gap:8}}>
          <Button id="race" label="模拟乱序返回" action={race}/>
          <Button id="fail-search" label="模拟失败" action={()=>{fail.set(true);opened.set(true);query.set("兼容")}}/>
        </View>
      </View>
    }>
      <SearchPanel id="sample-query" placeholder="搜索会话、项目或消息" query={query}
        close={close} items={items()} scopes={["会话","项目","消息","文件"]} busy={remote.busy()}
        error={remote.failed()?"消息搜索失败":""} retry={remote.retry}
        maxHeight={room()-(remote.failed()?151:109)}/>
    </If>
  </View>;
}

function Composition(p:Props){
  const selection=signal(1),draft=signal(""),focused=signal(false);
  const data=[{total:68,limit:100},{total:92,limit:100},{total:92,limit:80},{total:92,limit:0}];
  const meter=()=>data[selection()];
  return <View style={{width:"100%",maxWidth:522,gap:14}}>
    <Segments compact id="sample-capacity" label="模拟容量" options={["正常","接近","超出","未知"]} selected={selection()}
      change={i=>{selection.set(i);p.scene.record("容量",meter().total+" / "+(meter().limit||"未知"))}}/>
    <View style={composerSurface(focused(),false)}>
      <View style={{borderRadius:23,padding:15,gap:14,backgroundColor:t().raised}}>
        <Input multiline testID="sample-input" value={draft()} onChange={e=>draft.set(e.value)}
          onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)} placeholder="想从哪里开始？"
          style={{height:54,...text(15),placeholderColor:t().muted,backgroundColor:"transparent",padding:6}}/>
        <View style={{...row,gap:8,paddingHorizontal:4}}>
          <Icon name="codex" size={18}/><Text style={{...text(13,530),flex:1,numberOfLines:1}}>{p.long?"Codex · 兼容性检查与持续审查":"Codex"}</Text>
          <Text style={muted()}>{meter().total} / {meter().limit||"未知"}</Text>
          <CapacityRing total={meter().total} limit={meter().limit} unknown={!meter().limit}/>
        </View>
      </View>
    </View>
    <If when={selection()===2}><StateLine tone="waiting" title="预计超出 12 tokens" detail="核对固定材料和压缩范围"/></If>
  </View>;
}
function Approvals(p:Props){
  const done=signal(["",""]);
  function decide(i:number,value:string){
    if(done()[i])return;
    done.update(prev=>prev.map((x,j)=>j===i?value:x));
    p.scene.record("AB"[i],value);
  }
  return <View style={surface()}>
    <PageHeading title={"待决定 · "+done().filter(x=>!x).length}/>
    <Each of={["A · Codex","B · Claude Code"]}>{(name,i)=>
      <View style={{gap:7}}>
        <StateLine title={name()} tone={done()[i()]?"done":"waiting"} detail={done()[i()]||(p.long?"修改兼容性适配与客户端版本约束文档":i()?"更新说明":"调整接口")}/>
        <If when={!done()[i()]}><View style={{...row,justifyContent:"flex-end",gap:7}}>
          <Button id={"deny-"+i()} label="拒绝" action={()=>decide(i(),"已拒绝")}/>
          <Button id={"allow-"+i()} label="仅本次允许" primary action={()=>decide(i(),"已批准")}/>
        </View></If>
      </View>
    }</Each>
    <Button label="重新演示" action={()=>done.set(["",""])}/>
  </View>;
}
function Versions(p:Props){
  const live=signal(1),next=signal(2),preview=signal(0);
  const stale=()=>!!preview()&&preview()!==next();
  return <View style={surface()}>
    <PageHeading title={"运行中 · V"+live()} subtitle={"已保存到 V"+next()}/>
    <If when={preview()}><StateLine icon="workflow" tone={stale()?"waiting":"active"}
      title={stale()?"版本已更新，请刷新预览":"V"+live()+" → V"+preview()}
      detail="1 个节点受影响 · 1 项权限需重审"/></If>
    <View style={{...row,gap:6,flexWrap:"wrap"}}>
      <Button id="version-new" label="保存下一版" action={()=>next.update(n=>n+1)}/>
      <Button id="version-preview" label={preview()?"刷新预览":"查看影响"} disabled={live()===next()} action={()=>{preview.set(next());p.scene.record("预览","V"+next())}}/>
      <Button id="version-apply" label="应用" primary disabled={!preview()||stale()} action={()=>{live.set(preview());preview.set(0);p.scene.record("应用","V"+live())}}/>
    </View>
  </View>;
}

export function ControlSamples(p:Props){
  const key=p.scene.subject;
  return <View style={{...center,width:"100%",paddingHorizontal:16}}>
    <If when={key()==="menu"}><Menus scene={p.scene} long={p.long}/></If>
    <If when={key()==="segments"}><Strips scene={p.scene} long={p.long}/></If>
    <If when={key()==="preview"}><Reference scene={p.scene} long={p.long}/></If>
    <If when={key()==="compose"}><Composition scene={p.scene} long={p.long}/></If>
    <If when={key()==="decisions"}><Approvals scene={p.scene} long={p.long}/></If>
    <If when={key()==="versions"}><Versions scene={p.scene} long={p.long}/></If>
    <If when={key()==="search"}><Search scene={p.scene} long={p.long}/></If>
  </View>;
}
