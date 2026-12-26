// The lab owns playback and the editor. The board engine never reads the examples.
export const labMarkup = `
<div id="lab">
  <header class="toolbar">
    <div id="cases" role="group" aria-label="选择示例"></div>
    <select id="casePicker" aria-label="选择示例"></select>
    <div class="tools">
      <button type="button" id="theme" aria-label="切换明暗主题" title="切换明暗主题"></button>
      <button type="button" id="source" aria-expanded="false" aria-controls="inspector"></button>
    </div>
  </header>
  <main id="workspace">
    <section id="screen" aria-label="白板演示">
      <div id="pageScroll">
        <div class="page-inner">
          <div class="lead-line"><span class="sample">本地示例</span><span id="question"></span></div>
          <div id="stage"><div id="board" class="board"></div></div>
        </div>
      </div>
      <div id="transport">
        <div id="draftBox" hidden>
          <label for="draft">建议预览 · 不发送</label><input id="draft" readonly>
          <button id="dismiss" aria-label="关闭建议预览"></button>
        </div>
        <p id="caption" aria-live="polite"></p>
        <div class="playback">
          <button id="play" type="button"></button>
          <div id="steps" role="group" aria-label="选择画面阶段"></div>
          <div class="arrows">
            <span id="count"></span>
            <button id="back" aria-label="上一步" title="上一步"></button>
            <button id="next" aria-label="下一步" title="下一步"></button>
          </div>
        </div>
      </div>
    </section>
    <aside id="inspector" hidden aria-label="画板 JSON">
      <div class="edit-heading"><strong>画板 JSON</strong><button id="close" aria-label="关闭编辑器"></button></div>
      <div class="source-tabs">
        <button id="full">完整画面</button><button id="delta">本步增量</button>
        <button id="copy" aria-label="复制 JSON" title="复制 JSON"></button>
      </div>
      <textarea id="json" spellcheck="false" autocapitalize="off" autocomplete="off" autocorrect="off" aria-label="编辑 JSON"></textarea>
      <div id="hint" role="status"></div>
      <div class="edit-controls">
        <button id="restore">还原示例</button><button id="apply">应用修改</button>
      </div>
    </aside>
  </main>
</div>
`;
export const labStyles = String.raw`
html,body,#lab{height:100%;overflow:hidden}
#lab,#screen,#inspector{display:flex;flex-direction:column;min-width:0;min-height:0}
.toolbar,.tools,#cases,.arrows,.lead-line,.playback,#steps,.edit-heading,.source-tabs,.edit-controls,#draftBox{display:flex;align-items:center;gap:6px}
.toolbar{justify-content:space-between;min-height:54px;padding:9px 16px;gap:12px;border-bottom:1px solid var(--line)}
.tools,#cases{gap:3px}
.toolbar button{font-weight:500;color:var(--muted)}
button[aria-pressed=true],button[aria-expanded=true]{background:color-mix(in srgb,var(--blue) 10%,var(--surface));color:var(--blue);font-weight:570}
#casePicker{display:none;max-width:55%;background:var(--soft);border:0;border-radius:9px;padding:6px 10px;font-size:13px}
#workspace{display:flex;flex:1;min-height:0;position:relative}
#screen{flex:1;background:linear-gradient(155deg,var(--north) 0%,var(--back) 50%,var(--south) 120%)}
#pageScroll{flex:1;overflow:auto;overscroll-behavior:contain}
.page-inner{min-height:100%;width:100%;max-width:1040px;padding:20px clamp(16px,4vw,52px) 8px;margin:auto;display:flex;flex-direction:column;gap:18px}
.lead-line{justify-content:space-between;font-size:13px;gap:12px}
#question{background:color-mix(in srgb,var(--surface) 74%,transparent);padding:9px 15px;border-radius:17px 17px 4px 17px;max-width:min(78%,600px)}
.sample{display:inline-flex;align-items:center;gap:6px;color:var(--muted);white-space:nowrap;font-size:12px}
.sample:before{content:'';width:6px;height:6px;background:var(--blue);border-radius:50%}
#stage{display:flex;flex-direction:column;justify-content:center;flex:1;min-width:0}
#board{width:100%}
#transport{width:min(100%,966px);margin-inline:auto;padding:10px clamp(12px,2vw,24px) 18px}
#caption{font-size:14px;line-height:1.6;text-align:center;max-width:720px;margin:4px auto 16px;font-weight:520}
#draftBox{background:var(--surface);padding:7px 12px;margin-bottom:6px;font-size:12px;border-radius:12px;flex-wrap:wrap}
#draftBox input{min-width:85px;flex:1;background:var(--soft);border:0;padding:6px;font-size:13px}
.playback{background:var(--surface);padding:9px 12px;border-radius:17px;box-shadow:var(--shadow);justify-content:space-between;gap:12px;container-type:inline-size}
#play,#apply{background:var(--blue);color:var(--surface);font-weight:600;padding:7px 13px}
#play:hover,#apply:hover{filter:brightness(1.09)}
#steps{gap:3px;justify-content:center;flex-wrap:wrap}
#steps button{font-size:13px;padding:5px 10px;white-space:nowrap}
#count,#hint{font-size:12px;color:var(--muted)}
.arrows{gap:3px}.arrows button,.tools #theme,#close,#dismiss{padding:6px;min-width:32px}
#count{white-space:nowrap;margin-right:6px}
#inspector{width:clamp(308px,34%,450px);padding:15px;gap:12px;background:var(--surface);border-left:1px solid var(--line)}
.edit-heading,.edit-controls{justify-content:space-between}
.source-tabs button:last-child{margin-left:auto}
#json{flex:1;min-height:60px;resize:none;white-space:pre;tab-size:2;font:12px/1.65 ui-monospace,Menlo,monospace;display:block;border-radius:10px;padding:12px;border:1px solid var(--line);background:var(--back)}
#hint{overflow-wrap:anywhere;max-height:66px;overflow:auto}
#hint.error{color:var(--red)}
@media(max-width:840px){#cases{display:none}#casePicker{display:block}#inspector{position:absolute;inset:0 0 0 auto;z-index:5;width:min(96%,390px);box-shadow:var(--shadow)}}
@container(max-width:575px){#steps button{font-size:12px;padding:4px 7px}#steps button:not([aria-pressed=true]){display:none}}
@container(max-width:345px){#play{padding:6px 9px}#play span,#count{display:none}}
@media(max-height:540px){#caption{font-size:12px;margin:0 auto 6px}#transport{padding:6px 10px 9px}.toolbar{min-height:42px;padding-block:4px}.page-inner{padding-top:10px;gap:12px}}

`;
export const labScript = String.raw`
const byId=id=>document.getElementById(id);
const examples=JSON.parse(byId('fixtures').textContent);
const controlIcons={back:'prev',next:'next',copy:'copy',close:'close',dismiss:'close'};
for(const [id,k] of Object.entries(controlIcons))byId(id).innerHTML=icon(k,17);
byId('source').innerHTML=icon('code',17)+'JSON';
const symbols={weather:'cloud',performance:'chart',instances:'monitor',search:'search',parallel:'branch',bezier:'curve'};
const board=createBoard(byId('board'),text=>{
  stop();
  byId('draftBox').hidden=false;
  byId('draft').value=text;
  byId('draft').select();
});
let active=0,step=0,playing=false,timer,mode='full',custom=false;
let drafts={};
const example=()=>examples[active];
function hint(text,error=false){
  byId('hint').textContent=text;
  byId('hint').classList.toggle('error',error);
}
function writeCode(){
  byId('full').setAttribute('aria-pressed',String(mode==='full'));
  byId('delta').setAttribute('aria-pressed',String(mode==='delta'));
  const json=mode==='full'?board.scene:example().steps[step].patch;
  byId('json').value=drafts[mode]??JSON.stringify(json,null,2);
  byId('json').scrollTop=0;
  hint(mode==='full'?'应用后替换整幅画面。切换阶段将回到示例。':'在当前画面上合并修改。数组整体替换。');
}
function selectGroup(id,items,selected,render,action) {
  const container=byId(id);
  const children=items.map((item,i)=>{
    const b=document.createElement('button');
    b.type='button';
    b.innerHTML=render(item);
    b.setAttribute('aria-pressed',String(i===selected));
    b.onclick=()=>{stop();action(i)};
    return b;
  });
  const focused=container.contains(document.activeElement);
  container.replaceChildren(...children);
  if(focused)children[selected].focus({preventScroll:true});
}
function buttons() {
  const end=step===example().steps.length-1;
  byId('next').disabled=end;
  byId('back').disabled=step===0;
  const text=playing?'暂停':end?'重播':'播放';
  byId('play').innerHTML=icon(playing?'pause':end?'refresh':'play',15)+'<span>'+text+'</span>';
  byId('play').setAttribute('aria-label',text);
}
function show(i,n) {
  const changed=i!==active || !board.scene;
  const e=examples[i];
  if(changed)board.load(snapshotAt(e,n));
  else if(n===step+1&&!custom)board.apply(e.steps[n].patch);
  else board.seek(snapshotAt(e,n));
  active=i;
  step=n;
  custom=false;
  const s=e.steps[n];
  byId('casePicker').value=String(i);
  byId('draftBox').hidden=true;
  byId('caption').textContent=s.caption;
  byId('question').textContent=e.question;
  byId('count').textContent=(step+1)+' / '+e.steps.length;
  if(changed||n===0)byId('pageScroll').scrollTop=0;
  selectGroup('cases',examples,i,x=>icon(symbols[x.id],16)+esc(x.title),index=>show(index,0));
  selectGroup('steps',e.steps,n,x=>esc(x.title),j=>show(i,j));
  buttons();
  drafts={};
  writeCode();
}
function stop(){
  clearTimeout(timer);
  playing=false;
  buttons();
}
function queue(){
  timer=setTimeout(()=>{
    if(!playing)return;
    show(active,step+1);
    if(step===example().steps.length-1)stop();
    else queue();
  },3400);
}
byId('play').onclick=()=>{
  if(playing){stop();return}
  if(step===example().steps.length-1 || custom)show(active,0);
  playing=true;
  buttons();
  queue();
};
byId('casePicker').replaceChildren(...examples.map((e,i)=>new Option(e.title,String(i))));
byId('casePicker').onchange=e=>{stop();show(Number(e.target.value),0)};
byId('next').onclick=()=>{stop();show(active,step+1)};
byId('back').onclick=()=>{stop();show(active,step-1)};
byId('dismiss').onclick=()=>{byId('draftBox').hidden=true};
function toggleSource(){
  stop();
  const panel=byId('inspector');
  panel.hidden=!panel.hidden;
  byId('source').setAttribute('aria-expanded',String(!panel.hidden));
  if(panel.hidden)byId('source').focus({preventScroll:true});
}
byId('source').onclick=byId('close').onclick=toggleSource;
for(const id of ['full','delta'])byId(id).onclick=()=>{
  if(id===mode)return;
  drafts[mode]=byId('json').value;
  mode=id;
  writeCode();
};
byId('restore').onclick=()=>{stop();show(active,step)};
byId('apply').onclick=()=>{
  stop();
  try{
    const next=JSON.parse(byId('json').value);
    if(mode==='full')board.load(next);
    else board.apply(next);
    drafts={};
    custom=true;
    byId('caption').textContent='自定义预览 · 仅在本地生效';
    byId('draftBox').hidden=true;
    hint('已应用。切换阶段或还原示例即可退出预览。');
    if(matchMedia('(max-width:840px)').matches)toggleSource();
  }catch(error){
    hint('未应用 · '+error.message,true);
  }
};
byId('json').onfocus=stop;
byId('copy').onclick=async()=>{
  const editor=byId('json');
  try {
    await navigator.clipboard.writeText(editor.value);
    hint('已复制');
  }catch{
    editor.focus();editor.select();
    hint(document.execCommand('copy')?'已复制':'已选中，请使用系统复制快捷键。');
  }
};
function updateTheme(){
  const dark=document.documentElement.dataset.theme==='dark';
  byId('theme').innerHTML=icon(dark?'sun':'moon',17);
}
byId('theme').onclick=()=>{
  document.documentElement.dataset.theme=document.documentElement.dataset.theme==='dark'?'light':'dark';
  updateTheme();
};
document.addEventListener('visibilitychange',()=>{if(document.hidden)stop()});
document.addEventListener('keydown',e=>{
  if(e.key==='Escape'&&!byId('inspector').hidden){toggleSource();return}
  if(e.altKey||e.metaKey||e.ctrlKey||e.target.closest('input,select,textarea'))return;
  if(e.key==='ArrowRight'||e.key==='ArrowLeft'){
    e.preventDefault();byId(e.key==='ArrowRight'?'next':'back').click();
  }
});
updateTheme();
show(examples.findIndex(e=>e.id==='performance'),1);
`;
