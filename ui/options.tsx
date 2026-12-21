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

function accessDetail(a: Access): string {
  switch (a) {
    case "read":
      return tr("读取、搜索并审查项目文件", "Read, search, and review files");
    case "ask":
      return tr("修改前询问，命令可按范围授权", "Ask before edits; approve commands by scope");
    case "auto":
      return tr("自动修改项目文件，命令仍需批准", "Auto-edit files; shell commands still ask");
    case "full":
      return tr("本轮开放原生编辑，命令由 Legato 执行", "Full edits and managed command execution this turn");
  }
}

const accessKeys: Access[] = ["read", "ask", "auto", "full"];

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
  const choices=()=>accessKeys.filter(a=>c.grants().includes(a)&&(!c.multi()||a!=="full"));
  return <DropdownMenu open={open()} placement={c.sid()?"top":"bottom"} align="end" size="sm"
    onOpenChange={e=>e.open?open.set(true):close()} contentStyle={{width:328}}
    trigger={<ActionButton variant="ghost" size="sm" testID="access" accessibilityLabel={tr("本轮权限","Turn permission")}
      style={[actionLayout.row, {...row,gap:5,paddingHorizontal:props.compact?8:7,height:props.compact?26:28,borderRadius:props.compact?radii.inner:radii.button,
        backgroundColor:c.access()==="full"?t().warning+"16":open()?t().hover:"transparent"}]}
      hoverStyle={{backgroundColor:c.access()==="full"?t().warning+"22":t().hover}}>
      <If when={c.chatWidth()>530||props.compact}><Icon name="shield_check" size={13.5} color={c.access()==="full"?t().warning:open()?t().primary:t().muted}/></If>
      <Text style={c.access()==="full"?text(12.5,500,t().warning):open()?text(12.5,500,t().primary):muted(12.5,450)}>{c.multi()?nameOf(c.target()).replace(" Code","")+(c.team().filter(m=>m.harness===c.target()).length>1?" "+c.team().slice(0,c.index()+1).filter(m=>m.harness===c.target()).length:"")+" · ":""}{accessLabel(c.access())}</Text>
      <If when={props.compact}><Icon name="chevron_down" size={11} color={c.access()==="full"?t().warning:t().muted}/></If>
    </ActionButton>}>
    <If when={saved()}>{list=>
      <View style={{gap:7,padding:7}}>
        <Button label={tr("返回权限","Back")} action={()=>saved.set(null)}/>
        <If when={!list().length}><Text style={muted(12)}>{tr("此项目和当前会话暂无已保存授权","No saved command grants yet")}</Text></If>
        <Scroll style={{maxHeight:230}}>
          <Each of={list()} key={g=>g.id}>{g=>
            <View style={{gap:6,paddingVertical:7}}>
              <Text style={text(13,550)}>{g().command}</Text>
              <Text style={muted(11)}>{g().session?tr("本次会话","Session"):tr("此项目","Project")} · {g().dir}</Text>
              <Button label={tr("撤销授权","Revoke")} id={"revoke-grant-"+g().id} action={()=>load(g().id)}/>
            </View>
          }</Each>
        </Scroll>
      </View>
    }</If>
    <If when={!saved()&&confirm()}>
      <View style={{padding:10,gap:12}}>
        <Text style={{...text(13),lineHeight:20}}>{tr("下一条消息可直接修改项目、运行测试和构建。项目脚本会以你的身份运行，可能访问网络或影响项目外的文件。只对可信项目启用。","The next turn can directly modify files and run tests/builds under your user permissions. Enable only for trusted projects.")}</Text>
        <View style={{...row,justifyContent:"flex-end",gap:7}}>
          <Button label={tr("取消","Cancel")} action={close}/><Button label={tr("仅本轮允许","Allow This Turn")} action={()=>select("full")} primary/>
        </View>
      </View>
    </If>
    <If when={!saved()&&!confirm()}>
      <DropdownMenuLabel><Text>{tr("本会话 · ","Session · ")}{c.choice().plan?tr("计划模式仅可读取","Plan mode is read-only"):tr("项目权限","Project Permissions")}</Text></DropdownMenuLabel>
      <DropdownMenuRadioGroup value={c.access()} onChange={({value})=>select(value as Access)}>
        <Each of={choices()}>{a=>
          <DropdownMenuRadioItem testID={"access-"+a()} value={a()} description={accessDetail(a())} disabled={!!(c.choice().plan&&a()!=="read")} closeOnSelect={a()!=="full"}>
            <Text>{accessLabel(a())}</Text>
          </DropdownMenuRadioItem>
        }</Each>
      </DropdownMenuRadioGroup>
      <If when={!c.multi()&&c.access()!=="full"&&!c.choice().plan}>
        <DropdownMenuSeparator/>
        <DropdownMenuItem onSelect={()=>{c.remember();close();}}>
          <Text>{tr(`将「${accessLabel(c.access())}」记为此项目默认权限`,`Remember "${accessLabel(c.access())}" as default for project`)}</Text>
        </DropdownMenuItem>
      </If>
      <If when={c.sid()&&c.cwd()}>
        <If when={c.multi()||c.access()==="full"||!!c.choice().plan}><DropdownMenuSeparator/></If>
        <DropdownMenuItem testID="saved-grants" closeOnSelect={false} onSelect={()=>load()}>
          <Text>{tr("管理命令授权","Manage Command Grants")}</Text>
        </DropdownMenuItem>
      </If>
    </If>
  </DropdownMenu>;
}
