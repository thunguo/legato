import { View,Text,Scroll,Overlay,signal,computed,type ViewRef } from "nsh";
import { type Client, type Access, accessName } from "./client";
import { Icon, Button, text, muted, theme as t, row } from "./common";
type Props={c:Client};

const details:Record<Access,string>={
  read:"读取、搜索并审查项目文件",
  ask:"修改文件、运行命令前逐次询问",
  auto:"自动修改项目文件，命令仍需批准",
  full:"仅本轮允许编辑和运行支持的检查命令"
};
const flyout=()=>({padding:6,borderRadius:15,width:292,borderColor:t().border,borderWidth:1,backgroundColor:t().raised,
  boxShadow:"0 6px 32px #0000001f, 0 2px 5px #0000000d"});
export function Permission(props:Props){
  const {c}=props;
  const open=signal(false),confirm=signal(false);
  let anchor!:ViewRef;
  function close(){open.set(false);confirm.set(false)}
  function select(a:Access){if(a==="full"&&!confirm()){confirm.set(true);return;} c.permission(a);close();}
  return <View>
    <View role="button" ref={v=>anchor=v} testID="access" accessibilityLabel="本轮权限" onPress={()=>open.update(v=>!v)}
      style={{...row,gap:5,paddingHorizontal:6,height:30,borderRadius:8}} hoverStyle={{backgroundColor:t().hover}}>
      <Icon name="shield_check" size={14} color={c.access()==="full"?t().orange:t().muted}/>
      <Text style={c.access()==="full"?text(12,500,t().orange):muted(12,500)}>{accessName[c.access()]}</Text>
    </View>
    <If when={open()}>
      <Overlay anchor={anchor} align="end" placement="bottom" offset={6} margin={14} onCancel={close} onPressOutside={close} style={flyout()}>
        <Text style={{...muted(11,550),margin:9}}>本会话 · {c.choice().plan?"计划模式仅可读取":"项目权限"}</Text>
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
        </If>
      </Overlay>
    </If>
  </View>;
}

export function Models(props:Props){
  const {c}=props;
  const open=signal(false),rows=computed(()=>c.catalog()[c.target()]||[]);
  const current=computed(()=>rows().find(m=>m.id===c.config().model));
  let anchor!:ViewRef;
  const hide=()=>open.set(false);
  function toggle(){open.update(v=>!v);if(open()&&!rows().length)void c.loadModels()}
  return <View style={{flexShrink:1,minWidth:24}}>
    <View role="button" testID="models" accessibilityLabel="选择模型与推理强度" ref={v=>anchor=v} onPress={toggle}
      style={{...row,gap:4,borderRadius:9,paddingHorizontal:6,height:32}} hoverStyle={{backgroundColor:t().hover}}>
      <Text style={{...muted(12,500),flexShrink:1,numberOfLines:1}}>{current()?.title||"默认模型"}{c.config().effort?" · "+c.config().effort:""}</Text>
      <Icon name="chevron_down" size={11}/>
    </View>
    <If when={open()}>
      <Overlay anchor={anchor} align="start" placement="bottom" offset={6} margin={14} onPressOutside={hide} onCancel={hide} style={flyout()}>
        <View style={{...row,padding:9}}>
          <Text style={{...muted(11,550),flex:1}}>{c.loading()?"正在读取本机模型…":"本机模型"}</Text>
          <View role="button" onPress={()=>void c.loadModels()}><Text style={text(12,500,t().blue)}>刷新</Text></View>
        </View>
        <Scroll style={{maxHeight:208}}>
          <Each of={[{id:"",title:"跟随本机配置",levels:[] as string[]},...rows()]} key={m=>m.id}>{m=>
            <View role="button" onPress={()=>{c.configure(m().id);if(!m().levels.length)hide();}}
              hoverStyle={{backgroundColor:t().hover}} style={{...row,borderRadius:9,padding:10,backgroundColor:c.config().model===m().id?t().fill:"transparent"}}>
              <Text style={{...text(13,500),flex:1,numberOfLines:1}}>{m().title}</Text>
              <If when={c.config().model===m().id}><Icon name="check" color={t().blue}/></If>
            </View>
          }</Each>
        </Scroll>
        <If when={current()?.levels.length}>
          <Text style={{...muted(11,550),margin:10}}>推理强度</Text>
          <View style={{...row,flexWrap:"wrap",gap:4,padding:4}}>
            <Each of={["",...(current()?.levels||[])]}>{level=>
              <View role="button" onPress={()=>{c.configure(c.config().model,level());hide();}} style={{padding:7,borderRadius:7,
                backgroundColor:c.config().effort===level()?t().faint:t().fill}}><Text style={text(12)}>{level()||"默认"}</Text></View>
            }</Each>
          </View>
        </If>
      </Overlay>
    </If>
  </View>;
}

