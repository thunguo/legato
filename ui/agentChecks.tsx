import {radii, actionLayout} from "./design";
import {Badge, Button as ActionButton, Input} from "nsh-longbridge";
import {Terminal, type TerminalRef} from "nsh/base";
import {View, Text, Canvas, Clipboard, signal, computed, effect, cleanup, openUrl, windowSize} from "nsh";
import {request, type Agent, type Capabilities, type Client, type Model, type QuotaWindow} from "./client";
import {tr} from "./i18n/index.ts";
import type {AgentAuthEvent, AuthMethodInfo, ProviderConfigView} from "./generated/protocol.ts";
import {
  onSetupPtyOutput,
  onV2Push,
  v2AgentAuthCancel,
  v2AgentAuthStart,
  v2AgentAuthState,
  v2AgentBindingSet,
  v2ProviderList,
  v2SetupLogs,
  v2SetupPtyClose,
  v2SetupPtyResize,
  v2SetupPtyStart,
  v2SetupPtyWrite,
} from "./v2Bridge";
import {quotaTickColor} from "./brandPalette";
import {center, dark, Icon, muted, row, text, theme as t} from "./common";
import {AgentMark} from "./agentMark";
import {Score, StatusMark} from "./agentScore";
import {money, quotaView, windowName} from "./quota";

type Props={c:Client;agent:Agent;back:()=>void};
const accent=()=>t().warning;
const plan=(a:Agent)=>a.id==="codex"?["path","service","initialize","account","models"]:
  a.id==="claude"?["path","environment","bridge","account","models"]:
  a.protocol==="rpc"?["path","service","state","available","models"]:["path","service","acp","session","models"];
const titles:Record<string,string[]>={
  path:["定位命令行工具","已找到命令行工具"],
  service:["启动本机服务","本机服务已启动"],
  initialize:["初始化 Codex","Codex 已响应"],
  environment:["检查运行环境","已找到运行环境"],
  bridge:["启动 Claude SDK","本机服务已响应"],
  account:["检查登录状态","已登录"],
  models:["读取模型目录",""],
  acp:["验证 ACP 握手","连接协议兼容"],
  session:["创建空白会话","空白会话创建成功"],
  state:["检查 Pi RPC","Pi 已响应"],
  available:["读取模型列表","已收到模型列表"],
};
const docs:Record<string,string>={
  codex:"https://developers.openai.com/codex/cli/",
  claude:"https://code.claude.com/docs/en/quickstart",
  antigravity:"https://antigravity.google/docs/cli/",
  opencode:"https://opencode.ai/docs/",
  pi:"https://pi.dev/",
  kimi:"https://moonshotai.github.io/kimi-code/",
  dsh:"https://github.com/deepseek-ai/deepseek-harness"
};
function status(cap:Capabilities){
  if(cap.state==="checking"&&cap.current==="quota")return "读取额度中";
  if(cap.state==="checking")return "检查中";
  if(cap.state==="ready")return "已连接";
  if(cap.state==="login")return "待登录";
  if(cap.issue==="timeout")return "连接超时";
  if(cap.issue==="protocol")return "版本不兼容";
  if(cap.issue==="missing")return "待安装";
  if(cap.issue==="models")return "待配置";
  return "连接受限";
}
function completed(key:string,cap:Capabilities){
  if(key==="models")return cap.models?.length?"找到 "+cap.models.length+" 个模型":"使用默认模型";
  if(key==="account"&&cap.accountType){
    if(cap.accountType==="API Key")return "已识别 API Key";
    if(cap.accountType==="本地配置")return "已识别本地配置";
    return "已识别 "+cap.accountType+" 账号";
  }
  return titles[key][1];
}
function displayModels(models:Model[]){
  // Keep equal and undated items in the order supplied by the tool.
  const time=(m:Model)=>m.releaseDate&&/^\d{4}-\d{2}-\d{2}/.test(m.releaseDate)?Date.parse(m.releaseDate)||0:0;
  return [...models].sort((a,b)=>time(b)-time(a));
}
const elapsed=(n:number)=>n<1000?n+" ms":(n/1000).toFixed(2)+" s";

export function Quiet(p:{id?:string;label:string;icon?:string;action:()=>void;primary?:boolean;disabled?:boolean}){
  const color=()=>p.primary?t().paper:t().muted;
  return <ActionButton variant={p.primary?"default":"ghost"} size="sm" testID={p.id} accessibilityLabel={p.label} disabled={p.disabled} onPress={()=>p.action()}
      style={[actionLayout.square, {...row,...center,gap:6,height:p.primary?35:32,paddingHorizontal:p.primary?16:8,borderRadius:p.primary?radii.round:radii.button,
      backgroundColor:p.primary?t().ink:"transparent",opacity:p.disabled?0.5:1}]}>
    <If when={p.icon}><Icon name={p.icon!} size={14} color={color()}/></If>
    <Text style={text(13,p.primary?510:430,color())}>{p.label}</Text>
  </ActionButton>;
}

function liveQuota(read:()=>Capabilities|undefined){
  const tick=signal(0);
  const view=computed(()=>{tick();return quotaView(read(),Date.now())});
  effect(()=>{
    const next=view().next;
    if(!next)return;
    const timer=setTimeout(()=>tick.update(n=>n+1),Math.max(1,next-Date.now()));
    return ()=>clearTimeout(timer);
  });
  return view;
}
function Balance(p:{windows:QuotaWindow[];compact?:boolean;listWidth?:number}){
  const large=()=>!!p.listWidth&&p.listWidth>=606;
  const bar=()=>p.listWidth?(large()?72:p.listWidth>=514?42:0):p.compact?0:46;
  return <View style={{...row,gap:large()?20:12,flexWrap:p.listWidth?"nowrap":"wrap",maxWidth:"100%"}}>
      <Each of={p.windows}>{q=>{
        const low=()=>q().remaining<=15;
        return <View style={{...row,gap:large()?7:5}}>
          <Text style={muted(large()?13:12,450)}>{windowName(q().minutes)}</Text>
          <If when={bar()>0}>
            <Canvas accessibilityLabel={windowName(q().minutes)+"剩余 "+q().remaining+"%"} style={{width:bar(),height:large()?15:12}} draw={(g,{width,height})=>{
              const ticks=large()?18:12, pitch=width/ticks, fill=ticks*q().remaining/100;
              const shade=low()?t().warning:quotaTickColor(dark());
              for(let j=0;j<ticks;j++){
                const portion=Math.min(1,Math.max(0,fill-j));
                const h=height-(j%3===0?0:2);
                g.beginPath();g.roundRect(j*pitch+.45,(height-h)/2,pitch-.95,h,1.4);
                g.fillStyle=t().border;g.fill();
                if(portion>0){g.globalAlpha=portion;g.fillStyle=shade;g.fill();g.globalAlpha=1}
              }
            }}/>
          </If>
          <Text style={text(large()?15:p.listWidth?14:12,550,low()?t().warning:t().ink)}>{q().remaining+"%"}</Text>
        </View>
      }}</Each>
  </View>;
}

function Credits(p:{view:ReturnType<typeof quotaView>;list?:boolean}){
  return <View style={{...row,gap:10,maxWidth:"100%",flexWrap:p.list?"nowrap":"wrap"}}>
    <Each of={p.view.balances}>{b=>
      <Text style={{...text(p.list?15:14,550,!b().amount||p.view.unavailable?t().warning:t().ink),numberOfLines:1,flexShrink:1}}>{money(b())}</Text>
    }</Each>
    <If when={!p.list&&p.view.unavailable}><Text style={text(12,470,t().warning)}>不可用</Text></If>
  </View>;
}

const agentStateLabel=(kind:string)=>{
  if(kind==="ready")return tr("已连接","Ready");
  if(kind==="found")return tr("待检查","Detected");
  if(kind==="missing")return tr("待安装","Install");
  if(kind==="client")return tr("缺少 CLI","No CLI");
  if(kind==="login")return tr("待登录","Sign In");
  if(kind==="blocked")return tr("连接受限","Blocked");
  if(kind==="limited")return tr("额度受限","Limited");
  if(kind==="checking")return tr("检查中","Checking");
  return tr("待检查","Detected");
};
export function AgentRow(p:{agent:Agent;open:()=>void;width:number}){
  const a=()=>p.agent;
  const narrow=()=>p.width<440;
  const kind=()=>a().limited&&a().state==="ready"?"limited":a().state;
  const label=()=>kind()==="blocked"&&a().cap?.state==="blocked"?status(a().cap!):agentStateLabel(kind());
  const hint=()=>kind()==="client"?"已安装桌面应用，缺少命令行工具":kind()==="found"?"已发现本机入口，点击检查连接":a().cap?.reason||label();
  const quota=liveQuota(()=>kind()==="ready"?a().cap:undefined);
  const description=()=>[a().title,label(),quota().hint].filter(Boolean).join("，");
  return <ActionButton variant="ghost" size="sm" testID={"agent-"+a().id} accessibilityLabel={description()} onPress={()=>p.open()}
      style={[actionLayout.row, {...row,paddingHorizontal:narrow()?7:11,height:windowSize().height<680?46:56}]}>
    <View style={{...row,gap:narrow()?8:12,flex:1,minWidth:0}}>
      <AgentMark id={a().id} size={24}/>
      <Text style={{...text(14,520),numberOfLines:1,flex:1}}>{a().title}</Text>
    </View>
    <View tooltip={quota().hint} style={{...row,justifyContent:"center",gap:9,width:p.width>=606?314:p.width>=514?236:narrow()?132:144}}>
      <If when={quota().summary[0]?.group}>
        <Text style={{...muted(12,480),numberOfLines:1,flexShrink:1}}>{quota().summary[0]?.group}</Text>
      </If>
      <If when={quota().summary.length}><Balance windows={quota().summary} listWidth={p.width}/></If>
      <If when={quota().balances.length}><Credits view={quota()} list/></If>
    </View>
    <View style={{...row,justifyContent:"flex-end",gap:narrow()?8:12,...(narrow()?{width:102}:{flex:1})}}>
      <View testID={"status-"+a().id} tooltip={hint()} style={{...row,gap:narrow()?5:7,height:32}}>
        <StatusMark kind={kind()}/>
        <Text style={{...text(13,460,kind()==="ready"?t().success:t().muted),width:56,numberOfLines:1}}>{label()}</Text>
      </View>
      <Icon name="chevron_right" size={14}/>
    </View>
  </ActionButton>;
}

function ModelTags(p:{models:Model[]}){
  const models=computed(()=>displayModels(p.models)),all=signal(false);
  return <View testID="agent-models" style={{...row,flexWrap:"wrap",gap:7,paddingLeft:38,paddingBottom:10,paddingTop:1}}>
    <Each of={all()?models():models().slice(0,12)} key={m=>m.id}>{m=>
      <View tooltip={m().id} style={{paddingHorizontal:11,paddingVertical:5,borderRadius:radii.round,backgroundColor:t().fill,maxWidth:"100%"}}>
        <Text style={{...text(12,440,t().copy),lineHeight:16}}>{m().title||m().id}</Text>
      </View>
    }</Each>
    <If when={models().length>12}>
      <Quiet id="agent-more-models" label={all()?"收起":"+"+(models().length-12)} action={()=>all.set(!all())}/>
    </If>
  </View>;
}

function SetupMiniPty(p:{agentId:string;command?:string;onDone:()=>void;onClose:()=>void}){
  const sessionId=signal<string|null>(null);
  const runningCmd=signal(p.command||"");
  const exited=signal<number|null>(null);
  const err=signal("");
  let termRef:TerminalRef|undefined;
  let unsub:(()=>void)|undefined;
  let alive=true;

  async function launch(){
    if(sessionId()){
      void v2SetupPtyClose(sessionId()!);
      sessionId.set(null);
    }
    unsub?.();
    unsub=undefined;
    exited.set(null);
    err.set("");
    termRef?.reset();
    try{
      const started=await v2SetupPtyStart(p.agentId,p.command,88,18);
      if(!alive){void v2SetupPtyClose(started.session_id);return}
      sessionId.set(started.session_id);
      runningCmd.set(started.command);
      unsub=onSetupPtyOutput(started.session_id,ev=>{
        if(ev.chunk)termRef?.write(ev.chunk);
        if(ev.exited){
          exited.set(ev.exit_code??0);
          p.onDone();
        }
      });
      setTimeout(()=>termRef?.focus(),40);
    }catch(e){
      err.set((e as Error).message);
    }
  }

  void launch();
  cleanup(()=>{
    alive=false;
    unsub?.();
    if(sessionId())void v2SetupPtyClose(sessionId()!);
  });

  return <View testID={"mini-pty-"+p.agentId} style={{borderRadius:radii.field,borderWidth:1,borderColor:t().border,backgroundColor:t().fill,overflow:"hidden"}}>
    <View style={{...row,gap:8,paddingHorizontal:10,height:32,borderBottomWidth:1,borderColor:t().line}}>
      <Icon name="terminal" size={13} color={t().primary}/>
      <Text style={{...text(12,520),fontFamily:"Menlo",flex:1,numberOfLines:1}}>$ {runningCmd()||p.agentId}</Text>
      <If when={exited()!==null}>
        <Badge variant={exited()===0?"success":"destructive"}>
          {exited()===0?tr("已完成","Exited 0"):`Exit ${exited()}`}
        </Badge>
      </If>
      <ActionButton variant="ghost" size="xs" accessibilityLabel={tr("重新运行","Restart")} onPress={()=>void launch()}>
        {tr("重跑","Restart")}
      </ActionButton>
      <ActionButton variant="ghost" size="xs" accessibilityLabel={tr("关闭终端","Close Terminal")} onPress={p.onClose}>
        {tr("关闭","Close")}
      </ActionButton>
    </View>
    <If when={err()}>
      <Text style={{...text(12,480,t().danger),padding:10}}>{err()}</Text>
    </If>
    <Terminal
      ref={r=>{termRef=r}}
      style={{height:220,padding:8,backgroundColor:t().paper}}
      fontSize={12}
      lineHeight={17}
      cursorBlink
      accessibilityLabel={tr("应用内交互终端","In-App Interactive Terminal")}
      onData={({data})=>{const sid=sessionId();if(sid)void v2SetupPtyWrite(sid,data)}}
      onResize={({cols,rows})=>{const sid=sessionId();if(sid)void v2SetupPtyResize(sid,cols,rows)}}
    />
  </View>;
}

function Remedy(p:{c:Client;agent:Agent;cap:Capabilities;retry:()=>void}){
  const id=p.agent.id, key=()=>p.cap.steps?.find(s=>!s.ok)?.key;
  const login=()=>p.cap.state==="login", pi=()=>id==="pi"&&key()==="available";
  const install=()=>p.cap.issue==="missing"&&!p.agent.custom;
  const terminal=()=>!p.agent.custom&&(login()||pi());
  const methods=computed<AuthMethodInfo[]>(()=>p.agent.authMethods??[]);
  const setupLines=signal<string[]>(v2SetupLogs(id));
  const authState=signal<AgentAuthEvent|null>(v2AgentAuthState(id));
  const activeApiMethod=signal<AuthMethodInfo|null>(null);
  const apiKeyInput=signal("");
  const baseUrlInput=signal("");
  const authBusy=signal(false);
  const authError=signal("");
  const copied=signal(false);
  const ptyOpen=signal(false);
  const ptyCommand=signal<string|undefined>(undefined);
  const providers=signal<ProviderConfigView[]>([]);
  let lastOpenedUrl="";

  void v2ProviderList().then(res=>providers.set(res.providers.filter(x=>x.enabled))).catch(()=>{});

  cleanup(onV2Push(()=>{
    setupLines.set(v2SetupLogs(id));
    const nextAuth=v2AgentAuthState(id);
    authState.set(nextAuth);
    if(nextAuth?.stage==="awaiting_browser"&&nextAuth.auth_url&&nextAuth.auth_url!==lastOpenedUrl){
      lastOpenedUrl=nextAuth.auth_url;
      void openUrl(nextAuth.auth_url).catch(()=>{});
    }
    if(nextAuth?.stage==="succeeded"){
      authBusy.set(false);
      p.retry();
    }else if(nextAuth?.stage==="failed"||nextAuth?.stage==="cancelled"){
      authBusy.set(false);
    }
  }));

  const guidance=()=>{
    const cliTitle=p.agent.title.endsWith("CLI")?p.agent.title:p.agent.title+" CLI";
    if(install())return p.agent.app
      ?tr("已发现桌面应用，可直接在应用内终端一键安装 CLI 后自动完成检测。","Desktop app detected. Install the CLI in-app to finish setup automatically.")
      :tr("无需离开 Legato：可在应用内一键安装 "+cliTitle+"，或查看安装说明。","Install "+cliTitle+" right inside Legato, or open the installation guide.");
    if(pi())return tr("可在下方内嵌终端中运行 Pi 并输入 /login，或直接绑定第三方 API 供应商。","Run /login in the embedded terminal below, or bind a third-party API provider.");
    if(login())return tr("选择下方原生登录方式（仅在浏览器点一次确认），或直接绑定第三方 / 中转站 API 密钥。","Choose a native sign-in method below (browser confirmation only), or bind a third-party / relay API key.");
    if(p.cap.issue==="sdk")return tr("未找到 Claude Agent SDK，请检查桥接依赖。","Claude Agent SDK not found.");
    if(key()==="path"&&p.agent.custom)return tr("请检查可执行文件的路径和权限。","Check the executable path and permissions.");
    return p.cap.reason||tr("请检查本机配置后重试。","Check local configuration and retry.");
  };
  const link=()=>install()?docs[id]:p.cap.issue==="node"?"https://nodejs.org/":"";

  async function startNativeMethod(m:AuthMethodInfo){
    authError.set("");
    if(m.kind==="api_key"){
      activeApiMethod.set(activeApiMethod()?.id===m.id?null:m);
      return;
    }
    if(m.kind==="interactive_pty"){
      ptyCommand.set(undefined);
      ptyOpen.set(true);
      return;
    }
    activeApiMethod.set(null);
    authBusy.set(true);
    try{
      const res=await v2AgentAuthStart(id,m.id);
      authState.set(res.event);
      if(res.event.auth_url&&res.event.auth_url!==lastOpenedUrl){
        lastOpenedUrl=res.event.auth_url;
        void openUrl(res.event.auth_url).catch(()=>{});
      }
    }catch(e){
      authBusy.set(false);
      authError.set((e as Error).message);
    }
  }

  async function submitInlineApiKey(){
    const m=activeApiMethod();
    if(!m||!apiKeyInput().trim()){
      authError.set(tr("请输入 API Key","Enter an API key"));
      return;
    }
    authBusy.set(true);
    authError.set("");
    try{
      const res=await v2AgentAuthStart(id,m.id,apiKeyInput().trim(),baseUrlInput().trim()||undefined);
      authState.set(res.event);
      apiKeyInput.set("");
      activeApiMethod.set(null);
      p.retry();
    }catch(e){
      authError.set((e as Error).message);
    }finally{
      authBusy.set(false);
    }
  }

  async function bindProvider(prov:ProviderConfigView){
    authBusy.set(true);
    authError.set("");
    try{
      await v2AgentBindingSet(id,{
        mode:"legato_gateway",
        target_id:prov.id,
        default_model:prov.default_model??prov.models[0]??null,
      });
      await p.c.refresh(true);
      p.retry();
    }catch(e){
      authError.set((e as Error).message);
    }finally{
      authBusy.set(false);
    }
  }

  async function cancelAuth(){
    await v2AgentAuthCancel(id);
    authBusy.set(false);
  }

  async function copyText(val:string){
    try{
      await Clipboard.writeText(val);
      copied.set(true);
      setTimeout(()=>copied.set(false),1500);
    }catch{}
  }

  function openPtyForInstall(){
    const hint=id==="claude"?"npm install -g @anthropic-ai/claude-code":
      id==="codex"?"npm install -g @openai/codex":
      id==="opencode"?"brew install anomalyco/tap/opencode":
      id==="kimi"?"uv tool install kimi-cli":
      id==="pi"?"npm install -g @mariozechner/pi-coding-agent":undefined;
    ptyCommand.set(hint);
    ptyOpen.set(true);
  }

  const awaitingBrowser=()=>authState()?.stage==="awaiting_browser"||authState()?.stage==="starting";
  const awaitingDevice=()=>authState()?.stage==="awaiting_device_code";

  return <View style={{marginLeft:38,gap:12,paddingBottom:16}}>
    <Text style={{...muted(13),lineHeight:20}}>{guidance()}</Text>

    {/* Native structured auth methods when binary is installed and needs login */}
    <If when={terminal()&&methods().length>0}>
      <View testID={"auth-methods-"+id} style={{...row,gap:8,flexWrap:"wrap"}}>
        <Each of={methods()} key={m=>m.id}>{(m,idx)=>
          <Quiet
            id={"auth-method-"+id+"-"+m().id}
            primary={idx()===0&&activeApiMethod()?.id!==m().id}
            icon={m().kind==="api_key"?"shield_check":m().kind==="interactive_pty"?"terminal":"external_link"}
            disabled={authBusy()&&!awaitingBrowser()&&!awaitingDevice()}
            label={m().name}
            action={()=>void startNativeMethod(m())}
          />
        }</Each>
        <Quiet
          id={"open-pty-"+id}
          icon="terminal"
          label={ptyOpen()?tr("收起内嵌终端","Hide Terminal"):tr("内嵌终端登录","In-App Terminal")}
          action={()=>{ptyCommand.set(undefined);ptyOpen.set(!ptyOpen())}}
        />
        <Quiet id={"probe-"+id} icon="rotate_ccw" label={tr("重新检查","Re-check")} action={p.retry}/>
      </View>
    </If>

    {/* Fallback actions when installing or non-login diagnostics */}
    <If when={!terminal()||methods().length===0}>
      <View style={{...row,gap:10,flexWrap:"wrap"}}>
        <If when={install()}>
          <Quiet id={"install-"+id} primary label={tr("在应用内终端安装","Install In-App")} icon="terminal" disabled={p.c.pending()} action={openPtyForInstall}/>
        </If>
        <If when={link()}>
          <Quiet id="agent-help" primary={!install()} label={tr("打开安装页","Install Docs")} icon="external_link" disabled={p.c.pending()} action={()=>void openUrl(link())}/>
        </If>
        <Quiet id={"probe-"+id} primary={!install()&&!link()} icon="rotate_ccw" label={tr("重新检查","Re-check")} action={p.retry}/>
      </View>
    </If>

    {/* Live OAuth Browser / Device Code status strip */}
    <If when={authState()&&(awaitingBrowser()||awaitingDevice()||authState()!.stage==="failed"||authState()!.stage==="succeeded")}>
      <View testID={"auth-status-"+id} style={{padding:12,borderRadius:radii.field,backgroundColor:t().fill,gap:8}}>
        <View style={{...row,gap:8,flexWrap:"wrap"}}>
          <Badge variant={authState()!.stage==="succeeded"?"success":authState()!.stage==="failed"?"destructive":"default"}>
            {authState()!.stage==="succeeded"?tr("已授权","Authorized"):
             authState()!.stage==="failed"?tr("未完成","Incomplete"):
             awaitingDevice()?tr("等待设备码确认","Awaiting Device Code"):
             tr("等待浏览器授权","Awaiting Browser")}
          </Badge>
          <Text style={{...text(12,480),flex:1}}>{authState()!.message}</Text>
        </View>
        <If when={authState()!.device_code}>
          <View selectable style={{...row,gap:10,alignItems:"center"}}>
            <Text style={{...text(18,650,t().primary),fontFamily:"Menlo",letterSpacing:2}}>{authState()!.device_code}</Text>
            <ActionButton variant="outline" size="xs" onPress={()=>void copyText(authState()!.device_code!)}>
              {copied()?tr("已复制","Copied"):tr("复制设备码","Copy Code")}
            </ActionButton>
          </View>
        </If>
        <View style={{...row,gap:8,flexWrap:"wrap"}}>
          <If when={authState()!.auth_url||authState()!.verification_uri}>
            <ActionButton variant="default" size="xs" onPress={()=>void openUrl((authState()!.auth_url||authState()!.verification_uri)!)}>
              {tr("在浏览器打开授权页","Open Auth Page")}
            </ActionButton>
            <ActionButton variant="outline" size="xs" onPress={()=>void copyText((authState()!.auth_url||authState()!.verification_uri)!)}>
              {copied()?tr("已复制链接","Copied"):tr("复制授权链接","Copy Link")}
            </ActionButton>
          </If>
          <If when={awaitingBrowser()||awaitingDevice()}>
            <ActionButton variant="ghost" size="xs" onPress={()=>void cancelAuth()}>
              {tr("取消","Cancel")}
            </ActionButton>
          </If>
        </View>
      </View>
    </If>

    {/* Inline encrypted API Key entry (zero leave, zero global pollution) */}
    <If when={activeApiMethod()}>
      {m=><View testID={"inline-api-key-"+id} style={{padding:12,borderRadius:radii.field,backgroundColor:t().fill,gap:10}}>
        <Text style={text(13,560)}>{m().name} · {tr("加密存入 Legato Vault（进程级隔离）","Encrypted in Legato Vault (Scoped)")}</Text>
        <Input
          cleanable={false}
          testID={"inline-key-input-"+id}
          accessibilityLabel="API Key"
          masked
          value={apiKeyInput()}
          placeholder="sk-... / AIza..."
          autoCorrect={false}
          onChange={e=>apiKeyInput.set(e.value)}
        />
        <Input
          cleanable={false}
          testID={"inline-url-input-"+id}
          accessibilityLabel={tr("自定义 Base URL（可选）","Custom Base URL (Optional)")}
          value={baseUrlInput()}
          placeholder={tr("自定义中转站 Base URL（留空使用官方地址）","Custom Relay Base URL (leave empty for official)")}
          autoCorrect={false}
          onChange={e=>baseUrlInput.set(e.value)}
        />
        <View style={{...row,gap:8}}>
          <Quiet id={"inline-key-save-"+id} primary icon="shield_check" disabled={authBusy()} label={tr("加密保存并立即启用","Save Encrypted & Enable")} action={()=>void submitInlineApiKey()}/>
          <Quiet label={tr("取消","Cancel")} action={()=>activeApiMethod.set(null)}/>
        </View>
      </View>}
    </If>

    <If when={authError()}>
      <Text style={text(12,480,t().danger)}>{authError()}</Text>
    </If>

    {/* Quick bind to existing Legato Gateway providers OR jump to Providers & Gateway */}
    <If when={terminal()}>
      <View style={{...row,gap:8,flexWrap:"wrap",paddingTop:6,borderTopWidth:1,borderColor:t().line}}>
        <Text style={muted(12)}>{tr("或使用第三方 / 中转站 API：","Or bind a third-party / relay provider:")}</Text>
        <Each of={providers().slice(0,4)} key={x=>x.id}>{prov=>
          <ActionButton variant="outline" size="xs" testID={"quick-bind-"+id+"-"+prov().id} onPress={()=>void bindProvider(prov())}>
            {prov().name}
          </ActionButton>
        }</Each>
        <ActionButton variant="ghost" size="xs" testID={"open-providers-from-"+id} onPress={()=>p.c.openSettings("供应商与网关")}>
          {tr("配置供应商与网关 →","Configure Providers & Gateway →")}
        </ActionButton>
      </View>
    </If>

    {/* Embedded interactive Mini-PTY */}
    <If when={ptyOpen()}>
      <SetupMiniPty agentId={id} command={ptyCommand()} onDone={p.retry} onClose={()=>ptyOpen.set(false)}/>
    </If>

    <If when={setupLines().length&&!ptyOpen()}>
      <View selectable style={{borderRadius:radii.field,backgroundColor:t().fill,padding:10,gap:4}}>
        <Text style={muted(11,550)}>{tr("引导输出","Setup Output")}</Text>
        <Text style={{...text(12,400,t().copy),fontFamily:"Menlo",lineHeight:18}}>{setupLines().slice(-8).join("\n")}</Text>
      </View>
    </If>
  </View>;
}

function Logs(p:{a:Agent;cap:Capabilities;back:()=>void}){
  const steps=()=>p.cap.steps||[], failure=steps().find(s=>!s.ok);
  const open=signal<string[]>([failure?.key||"models"]);
  const expanded=()=>open().length===steps().length;
  return <View testID="agent-logs" style={{gap:17}}>
    <View style={{...row,justifyContent:"space-between",marginHorizontal:-8}}>
      <Quiet id="close-agent-logs" icon="chevron_left" label={p.a.title} action={p.back}/>
      <Quiet id="toggle-agent-logs" label={expanded()?"收起全部":"展开全部"} action={()=>open.set(expanded()?[]:steps().map(s=>s.key))}/>
    </View>
    <View style={{...row,gap:11}}><AgentMark id={p.a.id} size={24}/><Text style={text(23,560)}>检查日志</Text></View>
    <View style={{...row,gap:18,marginTop:-9}}>
      <Text style={muted(13)}>{steps().filter(s=>s.ok).length+" 项通过"}</Text>
      <If when={failure}><Text style={text(13,440,accent())}>1 项未通过</Text></If>
      <Text style={muted(13)}>{elapsed(steps().reduce((sum,s)=>sum+s.ms,0))}</Text>
    </View>
    <View>
      <Each of={plan(p.a)}>{k=>{
        const entry=()=>steps().find(s=>s.key===k()),shown=()=>open().includes(k());
        return <View style={{borderTopWidth:1,borderColor:t().line}}>
          <ActionButton variant="ghost" size="sm" testID={"log-"+k()} disabled={!entry()} onPress={()=>open.set(shown()?open().filter(x=>x!==k()):[...open(),k()])}
      style={[actionLayout.row, {...row,height:50,gap:10}]}>
            <If when={entry()} else={<View style={{width:15,height:1,backgroundColor:t().border}}/>}>
              <Icon name={entry()?.ok?"check":"circle_alert"} size={15} color={entry()?.ok?t().success:accent()}/>
            </If>
            <Text style={{...text(14,510,entry()?t().ink:t().muted),flex:1}}>{titles[k()][0]}</Text>
            <Text style={muted(12)}>{entry()?elapsed(entry()!.ms):"未执行"}</Text>
            <If when={entry()}><Icon name={shown()?"chevron_down":"chevron_right"} size={13}/></If>
          </ActionButton>
          <If when={shown()?entry():undefined}>{step=>
            <View style={{marginLeft:25,paddingBottom:19,gap:12}}>
              <View style={{borderLeftWidth:1,borderColor:t().border,paddingLeft:14,gap:8}}>
                <Each of={step().output?["执行","返回"]:["执行"]}>{label=>
                  <View style={{...row,alignItems:"flex-start",gap:12}}>
                    <Text style={{...muted(),lineHeight:19}}>{label()}</Text>
                    <Text style={{...text(12,400,label()==="执行"?t().copy:step().ok?t().success:accent()),fontFamily:"Menlo",lineHeight:19,flex:1}}>
                      {label()==="执行"?step().command:JSON.stringify(step().output,null,2)}
                    </Text>
                  </View>
                }</Each>
              </View>
              <Text style={text(13,450,step().ok?t().copy:accent())}>{step().result}</Text>
            </View>
          }</If>
        </View>
      }}</Each>
      <If when={p.cap.quotaNote}>
        <View style={{...row,borderTopWidth:1,borderColor:t().line,paddingVertical:15,gap:16}}>
          <Text style={muted(13,460)}>额度查询</Text>
          <Text style={{...muted(12),flex:1,textAlign:"right"}}>{p.cap.quotaNote}</Text>
        </View>
      </If>
    </View>
  </View>;
}

export function AgentChecks(p:Props){
  const {c}=p,id=p.agent.id,space=c.desk().id;
  const cap=signal<Capabilities>(p.agent.cap||{state:"found"});
  const limited=signal(!!p.agent.limited);
  const quota=liveQuota(()=>limited()?undefined:cap());
  const logs=signal(false), remove=signal(false),width=signal(640);
  const busy=()=>cap().state==="checking",ready=()=>cap().state==="ready";
  const kind=()=>ready()&&limited()?"limited":cap().issue==="missing"?"missing":cap().state;
  const color=()=>kind()==="ready"?t().success:busy()?t().primary:kind()==="limited"?t().warning:accent();
  const stepHeight=()=>windowSize().height<680?44:50;
  const stages=plan(p.agent);
  let alive=true, timer:number|undefined;
  cleanup(()=>{alive=false;clearTimeout(timer)});
  async function check(poll=false){
    if(!poll)cap.set({state:"checking",current:"path",steps:[]});
    try{
      const result=await request<Capabilities>("checkAgent",{id,poll,_space:space});
      if(!alive)return;
      if(result.error)throw new Error(result.error);
      if(result.state==="ready")limited.set(false);
      cap.set(result);
      if(result.state==="checking"){
        timer=setTimeout(()=>void check(true),135);
      }else{
        if(result.state==="ready"){
          c.dismissHarnessCallout();
          if(result.models)c.catalog.set({...c.catalog(),[id]:result.models});
        }
        void c.refresh(true);
      }
    }catch(e){
      if(!alive)return;
      cap.set({state:"blocked",reason:(e as Error).message});
    }
  }
  // A cached success can be shown immediately. New and blocked tools run on entry.
  if(p.agent.state!=="ready"||!p.agent.cap?.steps?.length||(!p.agent.custom&&!limited()&&quota().refresh))void check();
  return <View style={{maxWidth:654,width:"100%",alignSelf:"center"}} onLayout={e=>width.set(e.bounds.size.width)}>
      <If when={logs()} else={
        <View testID={"checks-"+id}>
          <View style={{...row,marginHorizontal:-8,flexWrap:"wrap"}}>
            <Quiet id="back-to-agents" label="全部工具" icon="chevron_left" action={p.back}/>
            <View style={{flex:1}}/>
            <If when={ready()}><Quiet id={"probe-"+id} label="重新检查" icon="rotate_ccw" action={()=>void check()}/></If>
            <Quiet id="agent-logs-open" label="检查日志" icon="file_diff" disabled={busy()||!cap().steps?.length} action={()=>logs.set(true)}/>
          </View>
          <View style={{...row,gap:15,marginVertical:7}}>
            <AgentMark id={id} size={width()<470?36:44}/>
            <View style={{gap:7,maxWidth:"54%"}}>
              <Text style={{...text(width()<470?23:29,560),letterSpacing:-.85,numberOfLines:1}}>{p.agent.title}</Text>
              <View style={{...row,gap:6}}><StatusMark kind={kind()}/><Text style={text(13,480,color())}>{kind()==="limited"?agentStateLabel("limited"):status(cap())}</Text></View>
            </View>
            <Score id={id}/>
          </View>
          <Each of={stages}>{(k,i)=>{
            const entry=()=>cap().steps?.find(x=>x.key===k());
            const ok=()=>!!entry()?.ok,failed=()=>entry()?.ok===false;
            const running=()=>busy()&&(cap().current||"path")===k();
            const summary=()=>ok()?completed(k(),cap()):failed()&&cap().state==="login"?"登录 "+p.agent.title:
              failed()&&cap().issue==="missing"?"安装命令行工具":titles[k()][0];
            return <View testID={"check-"+k()}>
              <If when={i()<stages.length-1}>
                <View style={{position:"absolute",left:11,width:1,top:stepHeight()/2+15,bottom:15-stepHeight()/2,
                  backgroundColor:ok()?(t().success+"44"):t().border}}/>
              </If>
              <View style={{...row,height:stepHeight(),gap:15}}>
                <View style={{...center,width:23}}>
                  <If when={ok()} else={
                    <View style={{...center,width:15,height:15,borderRadius:radii.field,borderWidth:1,borderColor:failed()?accent():running()?t().primary:t().border}}>
                      <If when={running()||failed()}><View style={{width:9,height:9,borderRadius:radii.round,backgroundColor:failed()?accent():t().primary}}/></If>
                    </View>
                  }>
                    <View style={{...center,width:20,height:20,borderRadius:radii.sheet,backgroundColor:t().success+"18"}}>
                      <Icon name="check" size={13} color={t().success}/>
                    </View>
                  </If>
                </View>
                <Text style={{...text(failed()?16:15,failed()?560:440,ok()||failed()||running()?t().ink:t().muted),flex:1}}>{summary()}</Text>
                <If when={ok()&&k()!=="path"&&entry()?.value}><Text style={{...muted(12),maxWidth:"40%",numberOfLines:1}}>{entry()?.value}</Text></If>
              </View>
              <If when={failed()}><Remedy c={c} agent={p.agent} cap={cap()} retry={()=>void check()}/></If>
              <If when={ok()&&k()==="models"&&cap().models?.length}><ModelTags models={cap().models||[]}/></If>
            </View>
          }}</Each>
          <If when={!busy()&&!cap().steps?.length}><Remedy c={c} agent={p.agent} cap={cap()} retry={()=>void check()}/></If>
          <If when={ready()}>
            <View style={{...row,flexWrap:"wrap",gap:12,paddingTop:16,marginTop:16,borderTopWidth:1,borderColor:t().line}}>
              <If when={quota().hint}>
                <View testID="quota-detail" tooltip={quota().hint} style={{gap:13,maxWidth:"100%",width:quota().groups.length>1||quota().groups[0]?.items.length>2||width()<570?"100%":undefined}}>
                  <Each of={quota().groups}>{g=>
                    <View style={{...row,gap:12,justifyContent:"space-between",flexWrap:"wrap"}}>
                      <Text style={{...muted(13,460),maxWidth:"100%"}}>{g().name||(quota().source?quota().source+" API Key":"剩余额度")}</Text>
                      <Balance windows={g().items} compact={width()<460}/>
                    </View>
                  }</Each>
                  <If when={quota().balances.length}>
                    <View style={{...row,gap:12,flexWrap:"wrap"}}>
                      <Text style={muted(13,460)}>{quota().source+" API Key"}</Text>
                      <Credits view={quota()}/>
                    </View>
                  </If>
                </View>
              </If>
              <View style={{flex:1}}/>
              <Quiet label={tr("切换 API / 网关","API / Gateway")} icon="shield_check" action={()=>c.openSettings("供应商与网关")}/>
              <Quiet label={tr("在会话中使用","Use in Chat")} action={()=>{c.select(id);c.go("chat")}}/>
              <Quiet id="checks-done" primary label={tr("完成","Done")} action={p.back}/>
            </View>
          </If>
          <If when={p.agent.custom}>
            <View style={{...row,marginTop:16,gap:12}}>
              <Text style={{...muted(),flex:1}}>{p.agent.path}</Text>
              <Quiet disabled={busy()} label={remove()?"确认移除入口，保留对话":"移除入口"} action={()=>remove()?void c.act("hub",{action:"remove",id},p.back):remove.set(true)}/>
            </View>
          </If>
        </View>
      }><Logs a={p.agent} cap={cap()} back={()=>logs.set(false)}/></If>
    </View>;
}
