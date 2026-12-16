import { View,Text,Scroll,Overlay,signal,computed,type ViewRef } from "nsh";
import { type Client, type Access, accessName } from "./client";
import { Icon, Button, flyout, text, muted, theme as t, row } from "./common";
type Props={c:Client};

const details:Record<Access,string>={
  read:"读取、搜索并审查项目文件",
  ask:"修改前询问，命令可按范围授权",
  auto:"自动修改项目文件，命令仍需批准",
  full:"本轮开放原生编辑，命令由 Legato 执行"
};

const modes=[
  {id:"compare",title:"并行比较",hint:"各自独立回答"},
  {id:"talk",title:"协作讨论",hint:"由第一位执行者主持"}
] as const;
export function TeamMode(p:Props&{focus:()=>void}){
  const {c}=p;
  const open=signal(false);
  let anchor!:ViewRef;
  function dismiss(){open.set(false);p.focus()}
  return <View>
    <View role="button" ref={v=>anchor=v} testID="team-mode" disabled={c.pending()}
      accessibilityLabel={c.mode()==="talk"?"协作讨论":"并行比较"} accessibilityState={{expanded:open()}}
      onPress={()=>open.update(v=>!v)} style={{...row,paddingHorizontal:4,gap:3,height:30,borderRadius:8,backgroundColor:open()?t().hover:"transparent"}}
      hoverStyle={{backgroundColor:t().hover}}>
      <Text style={muted(12,500)}>{c.mode()==="talk"?"讨论":"并行"}</Text>
      <If when={c.chatWidth()>445}><Icon name="chevron_down" size={11}/></If>
    </View>
    <If when={open()}>
      <Overlay anchor={anchor} align="start" placement={c.sid()?"top":"bottom"} offset={6} margin={12}
        onCancel={dismiss} onPressOutside={()=>open.set(false)} style={flyout(246)}>
        <Each of={modes}>{item=>
          <View role="button" testID={"mode-"+item().id} accessibilityLabel={item().title+" · "+item().hint}
            accessibilityState={{selected:c.mode()===item().id}} onPress={()=>{c.mode.set(item().id);dismiss()}}
            style={{...row,height:48,borderRadius:10,paddingHorizontal:10,backgroundColor:c.mode()===item().id?t().fill:"transparent"}}
            hoverStyle={{backgroundColor:t().hover}}>
            <View style={{flex:1,gap:3}}>
              <Text style={text(13,550)}>{item().title}</Text>
              <Text style={muted(11)}>{item().hint}</Text>
            </View>
            <If when={c.mode()===item().id}><Icon name="check" size={16} color={t().blue}/></If>
          </View>
        }</Each>
      </Overlay>
    </If>
  </View>
}

export function Permission(props:Props){
  const {c}=props;
  const open=signal(false),confirm=signal(false);
  type Grant={id:number;dir:string;command:string;session:number};
  const saved=signal<Grant[]|null>(null);
  function load(revoke?:number){
    const session=c.sid();
    void c.act("grants",{session,revoke},list=>{if(c.sid()===session&&open())saved.set(list)});
  }
  let anchor!:ViewRef;
  function close(){open.set(false);confirm.set(false);saved.set(null)}
  function select(a:Access){if(a==="full"&&!confirm()){confirm.set(true);return;} c.permission(a);close();}
  return <View>
    <View role="button" ref={v=>anchor=v} testID="access" accessibilityLabel="本轮权限" onPress={()=>open.update(v=>!v)}
      style={{...row,gap:5,paddingHorizontal:4,height:30,borderRadius:8}} hoverStyle={{backgroundColor:t().hover}}>
      <If when={c.chatWidth()>530}><Icon name="shield_check" size={14} color={c.access()==="full"?t().orange:t().muted}/></If>
      <Text style={c.access()==="full"?text(12,500,t().orange):muted(12,500)}>{c.multi()?letter(c.index())+" · ":""}{accessName[c.access()]}</Text>
    </View>
    <If when={open()}>
      <Overlay anchor={anchor} align="end" placement={c.sid()?"top":"bottom"} offset={6} margin={12} onCancel={close} onPressOutside={close} style={flyout()}>
        <Text style={{...muted(11,550),margin:9}}>本会话 · {c.choice().plan?"计划模式仅可读取":"项目权限"}</Text>
        <If when={saved()}>{list=>
          <View style={{gap:7,padding:7}}>
            <Button label="返回权限" action={()=>saved.set(null)}/>
            <If when={!list().length}><Text style={muted(12)}>此项目和当前会话暂无已保存授权</Text></If>
            <Scroll style={{maxHeight:230}}>
             <Each of={list()} key={g=>g.id}>{g=>
              <View style={{gap:6,paddingVertical:7}}>
               <Text style={text(13,550)}>{g().command}</Text>
               <Text style={muted(11)}>{g().session?"本次会话":"此项目"} · {g().dir}</Text>
               <Button label="撤销授权" id={"revoke-grant-"+g().id} action={()=>load(g().id)}/>
              </View>
             }</Each>
            </Scroll>
          </View>
        }</If>
        <If when={!saved()}>
        <If when={!confirm()} else={
          <View style={{padding:10,gap:12}}>
            <Text style={{...text(13),lineHeight:20}}>下一条消息可直接修改项目、运行测试和构建。项目脚本会以你的身份运行，可能访问网络或影响项目外的文件。只对可信项目启用。</Text>
            <View style={{...row,justifyContent:"flex-end",gap:7}}>
              <Button label="取消" action={close}/><Button label="仅本轮允许" action={()=>select("full")} primary/>
            </View>
          </View>
        }>
          <Each of={(Object.keys(details) as Access[]).filter(a=>c.grants().includes(a)&&(!c.multi()||a!=="full"))}>{a=>
            <View testID={"access-"+a()} role="button" disabled={c.choice().plan&&a()!=="read"} onPress={()=>select(a())}
              hoverStyle={{backgroundColor:t().hover}} style={{...row,gap:8,padding:10,borderRadius:10,
                opacity:c.choice().plan&&a()!=="read"?0.4:1,backgroundColor:c.access()===a()?t().fill:"transparent"}}>
              <View style={{flex:1,gap:4}}><Text style={text(13,550)}>{accessName[a()]}</Text>
                <Text style={muted(11)}>{details[a()]}</Text>
              </View>
              <If when={a()===c.access()}><Icon name="check" color={t().blue}/></If>
            </View>
          }</Each>
          <If when={!c.multi()&&c.access()!=="full"&&!c.choice().plan}>
            <View style={{height:1,backgroundColor:t().line,margin:5}}/>
            <View role="button" onPress={()=>{c.remember();close();}} style={{...row,borderRadius:9,padding:10}} hoverStyle={{backgroundColor:t().hover}}>
              <Text style={text(12,500,t().blue)}>将「{accessName[c.access()]}」记为此项目默认权限</Text>
            </View>
          </If>
          <If when={c.sid()&&c.cwd()}><Button id="saved-grants" label="管理命令授权" action={()=>load()}/></If>
        </If>
        </If>
      </Overlay>
    </If>
  </View>;
}

import {modelFor,levelName,intensity} from "./workbench";
import {type Instance,letter,nameOf} from "./client";
import {IconButton} from "./common";

export function Models(props:Props){
  const {c}=props;
  const open=c.modelOpen,field=signal(""),message=signal("");
  let anchor!:ViewRef;
  const preview=signal("");
  const hide=()=>{open.set(false);field.set("");message.set("");preview.set("")};
  const single=():Instance=>({harness:c.target(),access:c.access(),...c.config()});
  const members=computed(()=>c.multi()?c.team():[single()]);
  const editing=computed(()=>Math.max(0,Number(field().slice(1))||0));
  const current=computed(()=>members()[editing()]||members()[0]);
  const info=(p:Instance)=>modelFor(p,c.catalog());
  const available=(p:Instance)=>info(p)?.levels||[];
  const label=(p:Instance)=>info(p)?.title||p.model||"默认模型";
  const summary=(p:Instance)=>label(p)+(p.effort?" · "+levelName(p.effort):available(p).length?" · 默认":"");
  const title=computed(()=>c.multi()||!c.showModel()||c.chatWidth()<412?"模型":summary(single()));
  const keys=computed(()=>Object.keys(intensity).filter(x=>members().some(p=>available(p).includes(x))));
  const adjustable=()=>members().filter(p=>available(p).length);
  const picked=(level:string)=>adjustable().length>0&&adjustable().every(p=>p.effort===level);
  function edit(key:string){field.set(field()===key?"":key);message.set("");preview.set("")}
  function select(model:string){
    const p=current(),m=info({...p,model}),level=m?.levels.includes(p.effort)?p.effort:"";
    c.configureAt(editing(),model,level);
    message.set(p.effort&&!level?"旧档位不可用，已恢复默认强度":"");
    field.set("");
    if(!c.multi()&&!m?.levels.length&&!message())hide();
  }
  function levels(i:number,all=false){
    const options=()=>all?keys():available(members()[i]||single());
    const active=(level:string)=>all?picked(level):level===members()[i]?.effort;
    const scope=(x:string)=>members().map((m,j)=>!x||available(m).includes(x)?letter(j):"").filter(Boolean).join("、");
    function showScope(x:string){
      if(all)preview.set(x?"应用于 "+scope(x):"恢复各自默认强度");
    }
    function choose(x:string){
      preview.set("");
      if(all){
        const skipped=c.allEfforts(x);
        message.set((x?scope(x)+" 已设为"+levelName(x):"已恢复各自默认强度")+(skipped?" · "+skipped:""));
      }else{
        c.configureAt(i,members()[i].model,x);edit("");if(!c.multi())hide();
      }
    }
    return <View style={{...row,backgroundColor:t().fill,borderRadius:10,padding:3,gap:2,margin:5}}>
      <Each of={["",...options()]}>{level=>
        <View role="button" testID={(all?"bulk":"effort")+"-"+(level()||"default")} accessibilityState={{selected:active(level())}}
          accessibilityLabel={(all?"统一强度 · ":"推理强度 · ")+levelName(level())}
          onMouseEnter={()=>showScope(level())} onMouseLeave={()=>preview.set("")}
          onFocus={()=>showScope(level())} onBlur={()=>preview.set("")}
          accessibilityHint={all?"应用于 "+scope(level()):level()||"跟随模型默认强度"}
          onPress={()=>choose(level())} style={{height:27,flex:1,alignItems:"center",justifyContent:"center",borderRadius:7,backgroundColor:active(level())?t().raised:"transparent",boxShadow:active(level())?"0 1px 3px #00000017":"none"}} hoverStyle={{backgroundColor:active(level())?t().raised:t().hover}}>
          <Text style={text(12,active(level())?550:450,active(level())?t().ink:t().muted)}>{levelName(level())}</Text>
        </View>
      }</Each>
    </View>
  }
  const detail=()=>!c.multi()||field().startsWith("m");
  const heading=()=>detail()?(c.multi()?letter(editing())+" · ":"")+nameOf(current().harness)+" · 模型":"模型与推理强度";
  const rows=()=>c.catalog()[current().harness]||[];
  const missing=(p:Instance)=>c.catalogErrors()[p.harness]?"读取失败":!c.catalog()[p.harness]?"读取中":!p.model&&!info(p)&&c.catalog()[p.harness]?.length?"先选模型":"不可调";
  return <View style={{flexShrink:1,minWidth:42}}>
    <View role="button" testID="models" accessibilityLabel="选择模型与推理强度" ref={v=>anchor=v} onPress={()=>open()?hide():c.openModels()}
      tooltip={members().map((v,i)=>(c.multi()?letter(i)+" · ":"")+nameOf(v.harness)+"　"+summary(v)).join("\n")}
      style={{...row,gap:4,borderRadius:9,paddingHorizontal:4,height:32}} hoverStyle={{backgroundColor:t().hover}}>
      <If when={c.multi()&&c.chatWidth()>540}><Icon name="sliders_horizontal" size={14}/></If>
      <Text style={{...muted(12,500),flexShrink:1,numberOfLines:1}}>{title()}</Text>
      <If when={c.multi()&&members().some(m=>!!m.model||!!m.effort)}><View style={{width:5,height:5,borderRadius:3,backgroundColor:t().blue}}/></If>
      <If when={!c.multi()||c.chatWidth()<=540}><Icon name="chevron_down" size={11}/></If>
    </View>
    <If when={open()}>
      <Overlay anchor={anchor} align="start" placement={c.sid()?"top":"bottom"} offset={6} margin={12} onPressOutside={hide} onCancel={()=>field()?edit(""):hide()}
        style={flyout(c.multi()?402:294)}>
        <View style={{...row,height:36,paddingHorizontal:9,gap:6}}>
          <If when={detail()}>
            <If when={c.multi()}><IconButton icon="chevron_left" label="返回执行者列表" action={()=>edit("")}/></If>
            <Icon name={current().harness} size={17}/>
          </If>
          <Text style={{...text(13,570),flex:1,numberOfLines:1}}>{heading()}</Text>
          <IconButton icon="rotate_ccw" label="刷新本机模型" action={()=>c.openModels(true)} size={14}/>
          <View role="button" testID="finish-models" onPress={hide} style={{padding:5}}><Text style={text(13,500,t().blue)}>完成</Text></View>
        </View>
        <If when={detail()} else={
          <View>
            <View style={{...row,paddingHorizontal:10,height:25}}>
              <Text style={{...muted(11),flex:1}}>执行者</Text><Text style={{...muted(11),width:137}}>模型</Text><Text style={{...muted(11),width:68}}>Effort</Text>
            </View>
            <Each of={members()} key="index">{(m,i)=>
              <View style={{borderTopWidth:1,borderColor:t().line}}>
                <View style={{...row,height:40,paddingHorizontal:8,gap:5}}>
                  <View role="button" testID={"instance-"+i()} accessibilityState={{selected:c.index()===i()}}
                    accessibilityLabel={"切换到实例 "+letter(i())} tooltip={c.mode()==="talk"?"选择实例以调整主持人":"选择此实例以调整权限"}
                    onPress={()=>{c.editInstance(i());hide()}} style={{...row,flex:1,gap:5,height:30,paddingHorizontal:4,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
                    <Text style={text(12,550,c.index()===i()?t().blue:t().muted)}>{letter(i())}</Text><Icon name={m().harness} size={17}/>
                    <Text style={{...text(13,500),flex:1,numberOfLines:1}}>{nameOf(m().harness)}{c.mode()==="talk"&&!i()?" · 主持":""}</Text>
                  </View>
                  <View role="button" testID={"member-model-"+i()} onPress={()=>edit("m"+i())} accessibilityLabel={letter(i())+" 选择模型"} style={{...row,width:135,height:30,gap:4,paddingHorizontal:5,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
                    <Text style={{...text(12),flex:1,numberOfLines:1}}>{label(m())}</Text><Icon name="chevron_down" size={11}/>
                  </View>
                  <View role="button" testID={"member-effort-"+i()} disabled={!available(m()).length} accessibilityLabel={letter(i())+" 推理强度"} onPress={()=>edit("e"+i())}
                    style={{...row,width:70,height:30,borderRadius:7,paddingHorizontal:6,backgroundColor:field()==="e"+i()?t().faint:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
                    <Text style={{...muted(12),flex:1,numberOfLines:1}}>{available(m()).length?levelName(m().effort):missing(m())}</Text>
                    <If when={available(m()).length}><Icon name="chevron_down" size={11}/></If>
                  </View>
                </View>
                <If when={field()==="e"+i()}>{()=>levels(i())}</If>
              </View>
            }</Each>
            <If when={!field()&&keys().length}>
              <View style={{borderTopWidth:1,borderColor:t().line,paddingTop:7}}>
                <View style={{...row,paddingHorizontal:10,justifyContent:"space-between"}}>
                  <Text style={text(12,540)}>统一强度</Text>
                  <Text style={muted(11)}>{preview()||message()||adjustable().length+" / "+members().length+" 可调"+(["",...keys()].some(picked)?"":" · 分别设置")}</Text>
                </View>
                {levels(0,true)}
              </View>
            </If>
            <If when={!keys().length}><Text style={{...muted(12),margin:9}}>{message()||(c.loading()?"正在读取本机模型…":"选择提供推理强度的模型后可统一调整")}</Text></If>
          </View>
        }>
          <View>
            <Scroll style={{maxHeight:185}}>
              <Each of={[{id:"",title:"跟随本机配置"},...rows()]} key={m=>m.id}>{m=>
                <View role="button" testID={"model-"+(m().id||"default")} onPress={()=>select(m().id)}
                  hoverStyle={{backgroundColor:t().hover}} style={{...row,borderRadius:9,paddingHorizontal:10,height:34,backgroundColor:current().model===m().id?t().fill:"transparent"}}>
                  <Text style={{...text(13,450),flex:1,numberOfLines:1}}>{m().title}</Text>
                  <If when={current().model===m().id}><Icon name="check" color={t().blue}/></If>
                </View>
              }</Each>
            </Scroll>
            <If when={c.catalogErrors()[current().harness]||message()}><Text style={{...text(12,400,t().orange),margin:8,numberOfLines:3}}>{c.catalogErrors()[current().harness]||message()}</Text></If>
            <If when={!c.multi()&&available(current()).length}>
              <Text style={{...muted(12,500),margin:8}}>推理强度　Effort</Text>
              {levels(0)}
            </If>
            <If when={!available(current()).length&&!c.catalogErrors()[current().harness]}>
              <Text style={{...muted(12),margin:9}}>{c.loading()?"正在读取本机模型…":!rows().length?"未提供模型列表，沿用本机配置":!current().model?"选择模型后查看可用的推理强度":"此模型不提供可调的推理强度"}</Text>
            </If>
          </View>
        </If>
      </Overlay>
    </If>
  </View>
}

