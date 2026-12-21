import { actionLayout, radii } from "./design";
import { Button as ActionButton, DropdownMenu, DropdownMenuItem, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator } from "nsh-longbridge";
import { View, Text, Scroll, signal } from "nsh";
import { type Client, type Access, accessName, nameOf } from "./client";
import { tr } from "./i18n/index.ts";
import { fadeOut, Icon, Button, text, muted, theme as t, row } from "./common";
type Props={c:Client;compact?:boolean};

function accessLabel(a: Access): string {
  switch (a) {
    case "read":
      return tr("只读", "Read-only");
    case "ask":
      return tr("询问", "Ask");
    case "auto":
      return tr("自动编辑", "Auto Edit");
    case "full":
      return tr("完全访问", "Full Access");
    default:
      return accessName[a];
  }
}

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
    if(revoke==null)saved.set(saved()??[]);
    void c.act("grants",{session,revoke},list=>{if(c.sid()===session&&open())saved.set(list)});
  }
  function close(){fadeOut();open.set(false);confirm.set(false);saved.set(null)}
  function select(a:Access){
    if(a==="full"&&c.policy()){close();c.error.set("请先移除本次运行设置，再开启完全访问。");return}
    if(a==="full"&&!confirm()){confirm.set(true);return}
    c.permission(a);close();
  }
  const choices=()=>(Object.keys(details) as Access[]).filter(a=>c.grants().includes(a)&&(!c.multi()||a!=="full"));
  return <DropdownMenu open={open()} placement={c.sid()?"top":"bottom"} align="end" size="sm"
    onOpenChange={e=>e.open?open.set(true):close()} contentStyle={{width:328}}
    trigger={<ActionButton variant="ghost" size="sm" testID="access" accessibilityLabel="本轮权限"
      style={[actionLayout.row, {...row,gap:5,paddingHorizontal:props.compact?8:7,height:props.compact?26:28,borderRadius:props.compact?radii.inner:radii.button,
        backgroundColor:c.access()==="full"?t().warning+"16":open()?t().hover:"transparent"}]}
      hoverStyle={{backgroundColor:c.access()==="full"?t().warning+"22":t().hover}}>
      <If when={c.chatWidth()>530||props.compact}><Icon name="shield_check" size={13.5} color={c.access()==="full"?t().warning:open()?t().primary:t().muted}/></If>
      <Text style={c.access()==="full"?text(12.5,500,t().warning):open()?text(12.5,500,t().primary):muted(12.5,450)}>{c.multi()?nameOf(c.target()).replace(" Code","")+(c.team().filter(m=>m.harness===c.target()).length>1?" "+c.team().slice(0,c.index()+1).filter(m=>m.harness===c.target()).length:"")+" · ":""}{accessLabel(c.access())}</Text>
      <If when={props.compact}><Icon name="chevron_down" size={11} color={c.access()==="full"?t().warning:t().muted}/></If>
    </ActionButton>}>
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
    <If when={!saved()&&confirm()}>
      <View style={{padding:10,gap:12}}>
        <Text style={{...text(13),lineHeight:20}}>下一条消息可直接修改项目、运行测试和构建。项目脚本会以你的身份运行，可能访问网络或影响项目外的文件。只对可信项目启用。</Text>
        <View style={{...row,justifyContent:"flex-end",gap:7}}>
          <Button label="取消" action={close}/><Button label="仅本轮允许" action={()=>select("full")} primary/>
        </View>
      </View>
    </If>
    <If when={!saved()&&!confirm()}>
      <DropdownMenuLabel><Text>本会话 · {c.choice().plan?"计划模式仅可读取":"项目权限"}</Text></DropdownMenuLabel>
      <DropdownMenuRadioGroup value={c.access()} onChange={({value})=>select(value as Access)}>
        <Each of={choices()}>{a=>
          <DropdownMenuRadioItem testID={"access-"+a()} value={a()} description={details[a()]} disabled={!!(c.choice().plan&&a()!=="read")} closeOnSelect={a()!=="full"}>
            <Text>{accessName[a()]}</Text>
          </DropdownMenuRadioItem>
        }</Each>
      </DropdownMenuRadioGroup>
      <If when={!c.multi()&&c.access()!=="full"&&!c.choice().plan}>
        <DropdownMenuSeparator/>
        <DropdownMenuItem onSelect={()=>{c.remember();close();}}>
          <Text>将「{accessName[c.access()]}」记为此项目默认权限</Text>
        </DropdownMenuItem>
      </If>
      <If when={c.sid()&&c.cwd()}>
        <If when={c.multi()||c.access()==="full"||!!c.choice().plan}><DropdownMenuSeparator/></If>
        <DropdownMenuItem testID="saved-grants" closeOnSelect={false} onSelect={()=>load()}>
          <Text>管理命令授权</Text>
        </DropdownMenuItem>
      </If>
    </If>
  </DropdownMenu>;
}
