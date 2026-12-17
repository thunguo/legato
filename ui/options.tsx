import { View,Text,Scroll,signal,type ViewRef } from "nsh";
import { type Client, type Access, accessName, letter } from "./client";
import { fadeOut, Icon, Button, ring, motion, text, muted, theme as t, row } from "./common";
import {Sheet} from "./surfaces";
type Props={c:Client};

const details:Record<Access,string>={
  read:"读取、搜索并审查项目文件",
  ask:"修改前询问，命令可按范围授权",
  auto:"自动修改项目文件，命令仍需批准",
  full:"本轮开放原生编辑，命令由 Legato 执行"
};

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
