// Each component gets a fresh NSH window backed by an isolated in-memory runtime.
import {mkdtempSync,readFileSync,writeFileSync,rmSync,cpSync} from "node:fs";
import {spawnSync} from "node:child_process";
import {fileURLToPath} from "node:url";
const root=fileURLToPath(new URL("../",import.meta.url));
const read=file=>readFileSync(file,"utf8");
const cases=[
  ["agentChecks","Balance","windows={agent.cap.quota}","12%"],
  ["agentChecks","Credits","view={quotaView(agent.cap,Date.now())}","2.50"],
  ["agentChecks","ModelTags","models={agent.models}","id:agent-models"],
  ["agentChecks","Remedy",'c={c} agent={agent} cap={{state:"login"}} retry={noop}',"登录"],
  ["agentChecks","Logs","a={agent} cap={agent.cap} back={noop}","id:toggle-agent-logs"],
  ["agentChecks","AgentChecks","c={c} agent={agent} back={noop}","id:agent-logs-open"],
  ["agentScore","Score","total={4} done={1} pending={false}","id:agent-score"],
  ["assessment","Reviewer",'c={c} id="reviewer" current="codex" set={noop}',"id:reviewer"],
  ["assessment","Raw",'job={{kind:"review",harness:"codex",state:"done",stale:false,batch:"demo",slot:0,meta:{role:"review",lead:"codex",items:[]},turn:5,point:4,reply:"原文示例"}}',"#5 原文 · 检查点 4"],
  ["assessment","Assessment","c={c} turn={1} review={false}","id:outcome-refresh"],
  ["chat","CodexTime","info={{elapsedMs:1400,phase:'done',transport:'native',reused:false,forked:false,retries:0,firstMs:200,readyMs:100}}","首字"],
  ["continuity","Recovery",'c={c} turn={1} session={1} target="claude" harness="codex"',"id:inspect-1"],
  ["continuity","Policy","c={c}","id:rescue-mode"],
  ["continuity","Tasks","c={c}","id:todo-title"],
  ["continuity","EditEntry","c={c} entry={entry} close={noop}","id:queue-text"],
  ["continuity","Queue","c={c}","id:add-to-queue"],
  ["deliveryControls","Option",'label="允许" active={true} action={noop} id="allow"',"id:allow"],
  ["deliveryControls","Note",'body="操作说明"',"操作说明"],
  ["desk","Search","c={c}","id:desk-query"],
  ["dispatch","Checks",'value={run.policy} found={["npm test"]} criteria={[]} patch={noop}',"id:delivery-add"],
  ["dispatch","ProjectRules","c={c} session={1}","项目执行规范"],
  ["dispatch","ResumeDelivery","c={c} run={run}","id:resume-note"],
  ["dispatch","Summary","c={c} turn={1}","检查输出"],
  ["forge","Forge",'c={c} root={root} branch="main"',"id:forge-repo"],
  ["goals","TaskEditor","c={c}","id:goal-title"],
  ["goals","TaskSteps","c={c}","id:goal-use"],
  ["harnessCallout","HarnessCallout","width={540} open={noop} dismiss={noop}","id:harness-callout"],
  ["hub","Manage",'c={c} tab="自动路由" root={root}',"自动路由"],
  ["hub","Hub","c={c}","执行者"],
  ["memory","Origin","c={c} m={memory}","来源原文"],
  ["memory","PendingMemory","c={c} m={{...memory,state:'pending'}}","始终中文"],
  ["memory","Entry","c={c} m={memory}","始终中文"],
  ["memory","Policy","c={c}","自动提取"],
  ["mission","MissionCard",'c={c} run={{...run,state:"ask",request:{kind:"review",target:"claude",task:"独立检查",reason:"验证兼容性"}}}' ,"交付验证"],
  ["mission","DecisionCard",'c={c} item={{id:1,confidence:"high",topic:"决定主题",body:"决定内容",quote:"决定原文",scope:"project",state:"active",session:1,goal:0}}',"决定内容"],
  ["mixed","Mixed","c={c} g={group} close={noop}","组合变更 · 已选 0 块"],
  ["outline","OutlinePanel","c={c}","id:outline-query"],
  ["panel","Changes","c={c}","id:patch"],
  ["recipients","composerPicker.Profiles","","id:profile-本机方案"],
  ["references","SentImages",'c={c} ids={["1"]}',"图片 1"],
  ["repository","Git","c={c}","main"],
  ["repository","Repository","c={c} root={root}","main"],
  ["results","FileTree",'files={[{turn:1,written:1,path:"src/main.ts",harness:"codex",seen:0}]} focus={1} open={noop}',"id:diff-files"],
  ["review","ReviewSettings","c={c}","id:reviews-grant"],
  ["review","ReviewCard","c={c} r={review} inbox","检查结果"],
  ["settings","StoragePanel","c={c}","id:refresh-disk"],
  ["team","ActionInput",'value="继续" set={noop} placeholder="补充指令"',"id:round-input"],
  ["team","Discussion",'c={c} g={{...group,mode:"talk",state:"paused",lines:[{slot:0,turn:1,body:"讨论材料"}]}}',"讨论材料"],
  ["team","InlineDiff","m={group.members[0]}","client.ts"],
  ["workflow","Human",'c={c} q={{flow:7,node:"n1",session:1,run:1,version:1,title:"决策",rev:1,step:{title:"人工确认",version:1,state:"waiting",question:"是否通过",input:"示例"}}}',"id:human-note"],
  ["workflow","Actor",'c={c} m={{harness:"codex"}} apply={noop}',"id:node-effort"],
  ["workflow","Inspector","c={c} n={{...fx.nodes[0],kind:'read'}}","id:node-title"],
  ["workflow","Library","c={c}","id:template-name"],
  ["workflow","Proposal","c={c}","拟议修改 · 接口兼容"],
];
const setup=spawnSync("python3",["scripts/setup-nsh.py"],{cwd:root,stdio:"inherit"});
if(setup.status!==0)throw setup.error||Error("Cannot prepare NSH");
const expected=new Set(cases.map(([file,name])=>"mounted@ui/"+file+".tsx@"+name+"@"));
if(expected.size!==cases.length)throw Error("Duplicate component case");
const stage=mkdtempSync(root+"ComponentCheck");
function edit(file,before,after){
  const src=read(file),next=src.replace(before,after);
  if(next===src)throw Error("Fixture no longer matches "+file+" "+before);
  writeFileSync(file,next);
}
try{
  cpSync(root+"ui",stage,{recursive:true,filter:p=>!p.endsWith(".test.tsx")});
  edit(stage+"/client.ts",'"legato-native"','"./demoRuntime"');
  writeFileSync(stage+"/demoRuntime.ts",read(root+"playground/demoRuntime.ts")+"\n"+read(root+"playground/componentRuntime.ts.in"));
  edit(stage+"/demoRuntime.ts","const q=JSON.parse(raw);",'$& if(q.op==="media")return JSON.stringify({error:"图片已不可用"});const v=componentData(q); if(v!==undefined)return JSON.stringify({data:v});');
  cpSync(root+"playground/componentFixture.ts.in",stage+"/fixture.ts");
  let tests='import {open,test,expect} from "nsh/test";\n';
  tests+=read(root+"playground/componentActions.ts.in");
  for(const [i,[file,name,props,target]] of cases.entries()){
    const path=stage+"/"+file+".tsx";
    const [outer,nested]=name.split(".");
    // Only expose private renders in the disposable copy.
    if(nested)edit(path,"return Picker;","return "+nested+";");
    else if(!read(path).includes("export function "+name+"("))edit(path,"function "+name+"(","export $&");
    edit(path,new RegExp("function "+(nested||outer)+"\\([^\\n]*?\\)\\s*\\{"),'$&console.log("mounted@ui/'+file+'.tsx@'+name+'@");');
    writeFileSync(stage+"/case"+i+".tsx",`
import {mount,View} from "nsh";
import {quotaView} from "./quota";
import {fixture,group,root,noop,agent,entry,run,memory,review} from "./fixture";
import * as fx from "./demoRuntime";
import {${outer}} from "./${file}";
function Sample(){
  const c=fixture();
  ${nested?'const '+nested+'='+outer+'(c,noop);':''}
  return <View style={{flex:1,padding:20}}><${nested||outer} ${props}/></View>;
}
mount(Sample);`);
    tests+=`
test("${file}.${name}",async()=>{
  const app=await open("./case${i}.tsx",{width:1100,height:900});
  await app.wait(170);
  expect(app.texts().some(t=>/无法读取仓库|TypeError|ReferenceError/.test(t))).toBe(false);
  ${target.startsWith("id:")?'await app.waitFor('+JSON.stringify(target)+',{timeout:600});':'expect(app.texts().some(t=>t.includes('+JSON.stringify(target)+'))).toBe(true);'}
  await exercise(app,"${name}");
});\n`;
  }
  writeFileSync(stage+"/Components.test.tsx",tests);
  const result=spawnSync(process.env.NSH_BIN||"nsh",["test",stage.slice(root.length)+"/Components.test.tsx",...process.argv.slice(2)],{
    cwd:root,encoding:"utf8",maxBuffer:16*1024*1024
  });
  if(result.error)throw result.error;
  process.stdout.write(result.stdout);
  process.stderr.write(result.stderr);
  const log=result.stdout+"\n"+result.stderr;
  process.exitCode=result.status??1;
  if(!process.exitCode&&process.argv.length===2){
    const missing=[...expected].filter(marker=>!log.includes(marker));
    if(missing.length)throw Error("Missing render evidence: "+missing.join(", "));
    if(!log.includes(cases.length+" passed, 0 failed"))throw Error("Incomplete component run");
  }
  if(/warn a signal was written/.test(log))process.exitCode=1;
}finally{rmSync(stage,{recursive:true,force:true})}
