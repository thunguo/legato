// The composer shows Markdown as it is typed, but the draft stays the
// source the harness receives. Completed @ # $ tokens are measured here
// so the field can draw them as tags without removing them from the text.

export type ComposerWord={tag:string;query:string;start:number;end:number;apply?:(value:string)=>void};
export type DocNode={type?:string;text?:string;marks?:{type:string}[];attrs?:Record<string,unknown>;content?:DocNode[]};
export type TextRange={from:number;to:number};
export type ChipSpan=TextRange&{token:string};
export type MarkPaint=TextRange&{kind:"bold"|"italic"|"strike"|"code"};

export function composerDraft(markdown:string){
  return markdown.endsWith("\n")?markdown.slice(0,-1):markdown;
}

// Keep the draft separate from the assembled prompt. Only the draft can be
// forwarded to the title model, which can use a different Gateway provider.
export function composeMessage(draft:string,files:readonly {name:string;text:string}[],planning:boolean){
  const text=draft+files.map(f=>"\n\n["+(planning?"引用":"Legato 附件")+" · "+f.name+"]\n"+f.text).join("");
  return {text,titleInput:draft.trim()};
}

const primitive=/(^|\s)([@#$][^\s@#$]+(?:\s+\d+)?)(?=$|\s)/g;
const leadingSlash=/^(\/[a-z][a-z0-9-]*)(?=\s)/;
const leadingAmp=/^(&)(?=\s)/;
const codeHash=/^#(?:include|define|undef|ifdef|ifndef|if|elif|else|endif|pragma|error|warning|line|region|endregion|!|\[|#+$|[0-9a-fA-F]{3,8}$|\d+$)/i;
const shellVar=/^\$(?:[A-Z_][A-Z0-9_]*$|\d[\d.,]*$|[?*@#!\-$_]$|\{|\()/;
const commonLowerShellVars = new Set([
  "$path", "$dir", "$tmp", "$temp", "$file", "$files", "$line", "$url", "$uri",
  "$id", "$key", "$val", "$value", "$item", "$name", "$arg", "$args", "$env",
  "$foo", "$bar", "$baz", "$x", "$y", "$z", "$i", "$j", "$n", "$e", "$t",
  "$err", "$res", "$req", "$ctx", "$out", "$in", "$src", "$dst", "$cmd",
  "$msg", "$data", "$code", "$port", "$host", "$user", "$home", "$pwd",
  "$cwd", "$pid", "$rc", "$status", "$token", "$secret", "$branch", "$ref",
]);
const scopedNpm=/^@(?:types|babel|eslint|vitejs|tsconfig|emotion|radix-ui|tanstack|testing-library|angular|nestjs|vue|sveltejs|remix-run|next|vercel|aws-sdk|google-cloud|openai|anthropic-ai)\//i;

export function isFalsePositiveChipToken(token:string, knownSkills?: ReadonlySet<string>){
  if(token.startsWith("#"))return codeHash.test(token);
  if(token.startsWith("$")){
    if(shellVar.test(token))return true;
    const slug = token.slice(1).toLowerCase();
    if(knownSkills && knownSkills.has(slug))return false;
    if(commonLowerShellVars.has(token.toLowerCase()))return true;
    return false;
  }
  if(token.startsWith("@"))return scopedNpm.test(token);
  return false;
}

const markOrder=["code","strike","bold","italic"] as const;
const markToken:Record<(typeof markOrder)[number],string>={code:"`",strike:"~~",bold:"**",italic:"*"};

export type SlashMeta={icon:string;desc:string;accent:boolean};
export const slashMeta:Record<string,SlashMeta>={
  plan:{icon:"layers",desc:"计划模式 · 只读分析方案，不直接改文件",accent:true},
  workflow:{icon:"workflow",desc:"工作流拟图 · 生成活计划并在画布中编排步骤",accent:true},
  discuss:{icon:"corner_down_right",desc:"多模型讨论 · 切换至多位执行者只读讨论模式",accent:true},
  compare:{icon:"file_diff",desc:"并行方案对比 · 切换至多工作树并行对比模式",accent:true},
  context:{icon:"layers",desc:"检查本轮发送给执行者的上下文与容量",accent:true},
  files:{icon:"files",desc:"打开项目文件浏览器",accent:true},
  review:{icon:"file_diff",desc:"查看当前会话的代码变更与 Git 工作树",accent:true},
  overview:{icon:"compass",desc:"打开会话脉络与产物索引",accent:true},
  inbox:{icon:"inbox",desc:"打开待处理的审批与通知收件箱",accent:true},
  remember:{icon:"book_open",desc:"随手记住一条规则或记忆（也可用 & 开头）",accent:true}
};

function walk(node:DocNode,pos:number,inCode:boolean,head:number,chips:ChipSpan[],marks:MarkPaint[]|null,lineStart=false){
  if(typeof node.text==="string"){
    const code=inCode||node.marks?.some(mark=>mark.type==="code");
    if(!code){
      if(lineStart){
        const slash=leadingSlash.exec(node.text);
        if(slash){
          const from=pos,to=pos+slash[1].length;
          if(head<from||head>=to)chips.push({from,to,token:slash[1]});
        }else{
          const amp=leadingAmp.exec(node.text);
          if(amp){
            const from=pos,to=pos+amp[1].length;
            if(head<from||head>=to)chips.push({from,to,token:amp[1]});
          }
        }
      }
      primitive.lastIndex=0;
      let match:RegExpExecArray|null;
      while((match=primitive.exec(node.text))){
        const token=match[2];
        if(isFalsePositiveChipToken(token))continue;
        const from=pos+match.index+match[1].length;
        const to=from+token.length;
        if(head<from||head>=to)chips.push({from,to,token});
      }
      if(marks)streamingIn(node.text,pos,marks);
    }
    return pos+node.text.length;
  }
  const code=inCode||node.type==="codeBlock";
  let next=pos+1;
  let start=!code&&node.type==="paragraph";
  for(const child of node.content||[]){
    next=walk(child,next,code,head,chips,marks,start);
    start=!code&&child.type==="hardBreak";
  }
  return node.content?next+1:pos+1;
}

function streamingIn(text:string,pos:number,out:MarkPaint[]){
  const taken=new Array<boolean>(text.length).fill(false);
  const specs:{token:string;kind:MarkPaint["kind"];across:boolean}[]=[
    {token:"**",kind:"bold",across:true},
    {token:"~~",kind:"strike",across:true},
    {token:"`",kind:"code",across:true},
    {token:"*",kind:"italic",across:false}
  ];
  for(const spec of specs){
    let i=0;
    while(i<text.length){
      const star=spec.token==="*"&&(text[i-1]==="*"||text[i+1]==="*");
      if(taken[i]||star||!text.startsWith(spec.token,i)){i++;continue;}
      const content=i+spec.token.length;
      let end=text.indexOf(spec.token,content);
      if(spec.token==="*")while(end>=0&&text.startsWith("**",end))end=text.indexOf("*",end+2);
      if(end<0){
        const rest=text.slice(content);
        const space=spec.across?-1:rest.search(/\s/);
        const limit=space<0?text.length:content+space;
        if(limit>content)out.push({from:pos+content,to:pos+limit,kind:spec.kind});
        break;
      }
      for(let k=i;k<end+spec.token.length;k++)taken[k]=true;
      i=end+spec.token.length;
    }
  }
}

export function chipSpans(doc:DocNode,head:number){
  const out:ChipSpan[]=[];
  let pos=0;
  for(const child of doc.content||[])pos=walk(child,pos,false,head,out,null);
  return out;
}

export function chipRanges(doc:DocNode,head:number){
  return chipSpans(doc,head).map(({from,to})=>({from,to}));
}

// A chip occupies one position. Map a caret that sat on the original text.
export function mapChipPos(pos:number,spans:TextRange[]){
  let shift=0;
  for(const span of spans){
    if(pos<span.to)break;
    shift+=span.to-span.from-1;
  }
  return pos-shift;
}

export function streamingRanges(doc:DocNode){
  const out:MarkPaint[]=[];
  let pos=0;
  for(const child of doc.content||[])pos=walk(child,pos,false,-1,[],out);
  return out;
}

export function documentEnd(doc:DocNode){
  let pos=0;
  for(const child of doc.content||[])pos=walk(child,pos,false,-1,[],null);
  return Math.max(1,pos-1);
}

// Inspect the character immediately before a ProseMirror position so programmatic
// trigger insertion only adds a leading space when attached to prior text or a chip.
export function charBefore(doc:DocNode,target:number){
  let found="";
  function visit(node:DocNode,pos:number):number{
    if(typeof node.text==="string"){
      if(target>pos&&target<=pos+node.text.length)found=node.text[target-pos-1]||"";
      return pos+node.text.length;
    }
    if(node.type==="chip"){
      if(target===pos+1)found="x";
      return pos+1;
    }
    if(node.type==="hardBreak"){
      if(target===pos+1)found="\n";
      return pos+1;
    }
    let next=pos+1;
    for(const child of node.content||[])next=visit(child,next);
    return node.content?next+1:pos+1;
  }
  let pos=0;
  for(const child of doc.content||[])pos=visit(child,pos);
  return found;
}

function signature(node:DocNode){
  const have=new Set((node.marks||[]).map(mark=>mark.type));
  if(have.has("code"))return ["code"] as string[];
  return markOrder.filter(mark=>mark!=="code"&&have.has(mark));
}

function inline(nodes:DocNode[]){
  let out="",open:string[]=[];
  const close=(keep:number)=>{
    while(open.length>keep)out+=markToken[open.pop() as keyof typeof markToken];
  };
  for(const node of nodes){
    if(node.type==="hardBreak"){close(0);out+="\n";continue;}
    if(node.type==="chip"){
      close(0);
      out+=typeof node.attrs?.token==="string"?node.attrs.token:"";
      open=[];
      continue;
    }
    if(typeof node.text!=="string"||!node.text)continue;
    const next=signature(node);
    if(next[0]==="code"){close(0);out+=tick(node.text);open=[];continue;}
    let keep=0;
    while(keep<open.length&&keep<next.length&&open[keep]===next[keep])keep++;
    close(keep);
    for(const mark of next.slice(keep))out+=markToken[mark as keyof typeof markToken];
    out+=node.text;
    open=next;
  }
  close(0);
  return out;
}

function tick(text:string){
  const width=(text.match(/`+/g)||[]).reduce((n,run)=>Math.max(n,run.length),0)+1;
  const fence="`".repeat(width);
  const pad=text.startsWith("`")||text.endsWith("`")?" ":"";
  return fence+pad+text+pad+fence;
}

function blocks(node:DocNode):string{
  const type=node.type;
  if(type==="paragraph")return inline(node.content||[]);
  if(type==="heading")return "#".repeat(Math.min(6,Math.max(1,Number(node.attrs?.level)||1)))+" "+inline(node.content||[]);
  if(type==="blockquote")return (node.content||[]).map(blocks).join("\n\n").split("\n").map(line=>line?"> "+line:">").join("\n");
  if(type==="bulletList")return (node.content||[]).map(item=>"- "+nested(item)).join("\n");
  if(type==="orderedList"){
    const start=Number(node.attrs?.start)||1;
    return (node.content||[]).map((item,index)=>(start+index)+". "+nested(item)).join("\n");
  }
  if(type==="taskList")return (node.content||[]).map(item=>{
    const box=item.attrs?.checked?"[x]":"[ ]";
    return "- "+box+" "+nested(item);
  }).join("\n");
  if(type==="codeBlock"){
    const lang=typeof node.attrs?.language==="string"?node.attrs.language:"";
    const body=(node.content||[]).map(child=>child.text||"").join("").replace(/\n$/,"");
    return "```"+lang+"\n"+body+"\n```";
  }
  if(type==="horizontalRule")return "---";
  return (node.content||[]).map(blocks).filter(Boolean).join("\n\n");
}

function nested(item:DocNode){
  return (item.content||[]).map(blocks).join("\n").replaceAll("\n","\n  ");
}

export function composerSource(doc:DocNode){
  return (doc.content||[]).map(blocks).join("\n\n");
}
