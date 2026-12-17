import { View,Text,Scroll,signal,computed,effect,keymap,type ViewRef } from "nsh";
import { type Client, type Access, accessName } from "./client";
import { fadeOut, Icon, Button, ring, motion, text, muted, theme as t, row } from "./common";
import {Sheet} from "./surfaces";
import {Segments} from "./controls";
import {menuTrigger,NavigationMenu} from "./navigationMenu";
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
  const trigger=menuTrigger();
  return <View>
    <View role="button" ref={trigger.ref} testID="team-mode" disabled={c.pending()}
      accessibilityLabel={c.mode()==="talk"?"协作讨论":"并行比较"} accessibilityState={{expanded:trigger.open()}}
      onPress={trigger.toggle} style={{...row,paddingHorizontal:5,gap:3,height:30,borderRadius:9,backgroundColor:trigger.open()?t().hover:"transparent",...motion(90)}}
      focusVisibleStyle={ring()} hoverStyle={{backgroundColor:t().hover}}>
      <Text style={muted(12,500)}>{c.mode()==="talk"?"讨论":"并行"}</Text>
      <If when={c.chatWidth()>445}><Icon name="chevron_down" size={11}/></If>
    </View>
    <If when={trigger.open()}>
      <NavigationMenu trigger={trigger} width={256} placement={c.sid()?"top":"bottom"} title="协作方式"
        items={modes.map(m=>({id:"mode-"+m.id,label:m.title,icon:m.id==="talk"?"corner_down_right":"layers",
          detail:m.id==="talk"?"由 A · "+nameOf(c.team()[0].harness)+" 主持":m.hint,selected:c.mode()===m.id,
          action:()=>{if(!c.pending())c.mode.set(m.id);p.focus()}}))}/>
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
  function close(){fadeOut();open.set(false);confirm.set(false);saved.set(null)}
  function select(a:Access){if(a==="full"&&!confirm()){confirm.set(true);return;} c.permission(a);close();}
  return <View>
    <View role="button" ref={v=>anchor=v} testID="access" accessibilityLabel="本轮权限" onPress={()=>open()?close():open.set(true)} focusVisibleStyle={ring()}
      style={{...row,gap:5,paddingHorizontal:4,height:30,borderRadius:8}} hoverStyle={{backgroundColor:t().hover}}>
      <If when={c.chatWidth()>530}><Icon name="shield_check" size={14} color={c.access()==="full"?t().orange:t().muted}/></If>
      <Text style={c.access()==="full"?text(12,500,t().orange):muted(12,500)}>{c.multi()?letter(c.index())+" · ":""}{accessName[c.access()]}</Text>
    </View>
    <If when={open()}>
      <Sheet anchor={anchor} width={304} top={!!c.sid()} end close={close} back={()=>confirm()?confirm.set(false):saved()?saved.set(null):close()}>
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
            <View focusVisibleStyle={ring(true)} testID={"access-"+a()} role="button" accessibilityState={{selected:c.access()===a()}} disabled={c.choice().plan&&a()!=="read"} onPress={()=>select(a())}
              hoverStyle={{backgroundColor:t().hover}} style={{...row,...motion(90),gap:8,padding:10,borderRadius:10,
                opacity:c.choice().plan&&a()!=="read"?0.4:1,backgroundColor:c.access()===a()?t().fill:"transparent"}}>
              <View style={{flex:1,gap:4}}><Text style={text(13,550)}>{accessName[a()]}</Text>
                <Text style={muted(11)}>{details[a()]}</Text>
              </View>
              <If when={a()===c.access()}><Icon name="check" color={t().blue}/></If>
            </View>
          }</Each>
          <If when={!c.multi()&&c.access()!=="full"&&!c.choice().plan}>
            <View style={{height:1,backgroundColor:t().line,margin:5}}/>
            <View focusVisibleStyle={ring(true)} role="button" onPress={()=>{c.remember();close();}} style={{...row,borderRadius:9,padding:10}} hoverStyle={{backgroundColor:t().hover}}>
              <Text style={text(12,500,t().blue)}>将「{accessName[c.access()]}」记为此项目默认权限</Text>
            </View>
          </If>
          <If when={c.sid()&&c.cwd()}><Button id="saved-grants" label="管理命令授权" action={()=>load()}/></If>
        </If>
        </If>
      </Sheet>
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
  const hide=()=>{fadeOut();open.set(false);field.set("");message.set("");preview.set("");anchor?.focus()};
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
  const ranges=computed(()=>{
    const groups=new Map<string,string[]>();
    for(const level of keys()){
      const scope=members().flatMap((m,i)=>available(m).includes(level)?[letter(i)]:[]);
      if(scope.length===members().length)continue;
      const key=scope.join("、");
      groups.set(key,[...(groups.get(key)||[]),levelName(level)]);
    }
    return [...groups].map(([who,levels])=>levels.length===keys().length?"仅 "+who+" 可调":levels.join("、")+" 适用于 "+who).join("　");
  });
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
    const values=()=>["",...options()];
    return <View style={{margin:5}}>
      <Segments id={all?"bulk-intensity":"intensity-"+i} label={all?"统一推理强度":"推理强度"} compact
        testId={j=>(all?"bulk":"effort")+"-"+(values()[j]||"default")}
        options={values().map(levelName)} selected={values().findIndex(active)}
        preview={j=>j<0?preview.set(""):showScope(values()[j])}
        hint={all?j=>scope(values()[j]):undefined} change={j=>choose(values()[j])}/>
    </View>
  }
  const detail=()=>!c.multi()||field().startsWith("m");
  const heading=()=>detail()?(c.multi()?letter(editing())+" · ":"")+nameOf(current().harness)+" · 模型":"模型与推理强度";
  const rows=()=>c.catalog()[current().harness]||[];
  const modelRefs=new Map<string,ViewRef>();
  effect(()=>{
    if(!open()||!detail()){modelRefs.clear();return}
    const ids=["",...rows().map(v=>v.id)];
    let at=Math.max(0,ids.indexOf(current().model));
    const focus=()=>{
      const ref=modelRefs.get(ids[at]);
      ref?.focus();ref?.reveal({vertical:"nearest",animated:false});
    };
    const frame=requestAnimationFrame(focus);
    const move=(step:number)=>{cancelAnimationFrame(frame);at=(at+step+ids.length)%ids.length;focus()};
    const release=keymap.bind({down:()=>move(1),up:()=>move(-1)},{when:"always",forFocus:true});
    return ()=>{cancelAnimationFrame(frame);release()};
  });
  const missing=(p:Instance)=>c.catalogErrors()[p.harness]?"读取失败":!c.catalog()[p.harness]?"读取中":!p.model&&!info(p)&&c.catalog()[p.harness]?.length?"先选模型":"不可调";
  return <View style={{flexShrink:1,minWidth:42}}>
    <View role="button" testID="models" accessibilityState={{expanded:open()}} focusVisibleStyle={ring()} accessibilityLabel="选择模型与推理强度" ref={v=>anchor=v} onPress={()=>open()?hide():c.openModels()}
      tooltip={members().map((v,i)=>(c.multi()?letter(i)+" · ":"")+nameOf(v.harness)+"　"+summary(v)).join("\n")}
      style={{...row,gap:4,borderRadius:9,paddingHorizontal:5,height:32,backgroundColor:open()?t().faint:"transparent",...motion(90)}} hoverStyle={{backgroundColor:t().hover}}>
      <If when={c.multi()&&c.chatWidth()>540}><Icon name="sliders_horizontal" size={14}/></If>
      <Text style={{...muted(12,500),flexShrink:1,numberOfLines:1,textOverflow:"ellipsis-middle"}}>{title()}</Text>
      <If when={c.multi()&&members().some(m=>!!m.model||!!m.effort)}><View style={{width:5,height:5,borderRadius:3,backgroundColor:t().blue}}/></If>
      <If when={!c.multi()||c.chatWidth()<=540}><Icon name="chevron_down" size={11}/></If>
    </View>
    <If when={open()}>
      <Sheet anchor={anchor} width={c.multi()?402:294} top={!!c.sid()} close={hide} back={()=>field()?edit(""):hide()}>
        <View style={{...row,height:36,paddingHorizontal:9,gap:6}}>
          <If when={detail()}>
            <If when={c.multi()}><IconButton icon="chevron_left" label="返回执行者列表" action={()=>edit("")}/></If>
            <Icon name={current().harness} size={17}/>
          </If>
          <Text style={{...text(13,570),flex:1,numberOfLines:1}}>{heading()}</Text>
          <IconButton icon="rotate_ccw" label="刷新本机模型" action={()=>c.openModels(true)} size={14}/>
          <View role="button" focusVisibleStyle={ring(true)} testID="finish-models" onPress={hide} style={{padding:5}}><Text style={text(13,500,t().blue)}>完成</Text></View>
        </View>
        <If when={detail()} else={
          <View>
            <View style={{...row,paddingHorizontal:10,height:25}}>
              <Text style={{...muted(11),flex:1}}>执行者</Text><Text style={{...muted(11),width:137}}>模型</Text><Text style={{...muted(11),width:68}}>强度</Text>
            </View>
            <Each of={members()} key="index">{(m,i)=>
              <View style={{borderTopWidth:1,borderColor:t().line}}>
                <View style={{...row,height:40,paddingHorizontal:8,gap:5}}>
                  <View focusVisibleStyle={ring(true)} role="button" testID={"instance-"+i()} accessibilityState={{selected:c.index()===i()}}
                    accessibilityLabel={"切换到实例 "+letter(i())} tooltip={c.mode()==="talk"?"选择实例以调整主持人":"选择此实例以调整权限"}
                    onPress={()=>{c.editInstance(i());hide()}} style={{...row,...motion(90),flex:1,gap:5,height:30,paddingHorizontal:4,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
                    <Text style={text(12,550,c.index()===i()?t().blue:t().muted)}>{letter(i())}</Text><Icon name={m().harness} size={17}/>
                    <Text style={{...text(13,500),flex:1,numberOfLines:1}}>{nameOf(m().harness)}{c.mode()==="talk"&&!i()?" · 主持":""}</Text>
                  </View>
                  <View focusVisibleStyle={ring(true)} role="button" testID={"member-model-"+i()} tooltip={summary(m())} onPress={()=>edit("m"+i())} accessibilityLabel={letter(i())+" 选择模型"} style={{...row,width:135,height:30,gap:4,paddingHorizontal:5,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
                    <Text style={{...text(12),flex:1,numberOfLines:1,textOverflow:"ellipsis-middle"}}>{label(m())}</Text><Icon name="chevron_down" size={11}/>
                  </View>
                  <View focusVisibleStyle={ring(true)} role="button" testID={"member-effort-"+i()} tooltip={available(m()).length?summary(m()):missing(m())} disabled={!available(m()).length} accessibilityLabel={letter(i())+" 推理强度"} onPress={()=>edit("e"+i())}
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
                  <Text style={muted(11)}>{preview()||message()||adjustable().length+" / "+members().length+" 可调"+(["",...keys()].some(picked)?"":" · 各自设置")}</Text>
                </View>
                {levels(0,true)}
                <If when={ranges()}><Text style={{...muted(11),lineHeight:16,marginHorizontal:10,marginBottom:6}}>{ranges()}，其余实例保持原值</Text></If>
              </View>
            </If>
            <If when={!keys().length}><Text style={{...muted(12),margin:9}}>{message()||(c.loading()?"正在读取本机模型…":"选择提供推理强度的模型后可统一调整")}</Text></If>
          </View>
        }>
          <View>
            <Scroll style={{maxHeight:185}}>
              <Each of={[{id:"",title:"跟随本机配置"},...rows()]} key={m=>m.id}>{m=>
                <View role="button" ref={v=>modelRefs.set(m().id,v)} testID={"model-"+(m().id||"default")} onPress={()=>select(m().id)} tooltip={m().title} accessibilityState={{selected:current().model===m().id}} focusVisibleStyle={ring(true)}
                  hoverStyle={{backgroundColor:t().hover}} style={{...row,borderRadius:9,paddingHorizontal:10,height:34,backgroundColor:current().model===m().id?t().faint:"transparent"}}>
                  <Text style={{...text(13,450),flex:1,numberOfLines:1,textOverflow:"ellipsis-middle"}}>{m().title}</Text>
                  <If when={current().model===m().id}><Icon name="check" color={t().blue}/></If>
                </View>
              }</Each>
            </Scroll>
            <If when={c.catalogErrors()[current().harness]||message()}>
              <View style={{...row,padding:8,gap:8}}>
                <Text style={{...text(12,400,t().orange),flex:1,numberOfLines:3}}>{c.catalogErrors()[current().harness]||message()}</Text>
                <If when={c.catalogErrors()[current().harness]}><Button id="retry-models" label="重试" busy={c.loading()} action={()=>c.openModels(true)}/></If>
              </View>
            </If>
            <If when={!c.multi()&&available(current()).length}>
              <Text style={{...muted(12,500),margin:8}}>推理强度</Text>
              {levels(0)}
            </If>
            <If when={!available(current()).length&&!c.catalogErrors()[current().harness]}>
              <Text style={{...muted(12),margin:9}}>{c.loading()?"正在读取本机模型…":!rows().length?"未提供模型列表，沿用本机配置":!current().model?"选择模型后查看可用的推理强度":"此模型不提供可调的推理强度"}</Text>
            </If>
          </View>
        </If>
      </Sheet>
    </If>
  </View>
}

