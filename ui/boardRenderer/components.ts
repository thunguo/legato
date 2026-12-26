export const componentScript = String.raw`
const glyphs={
  thermometer:'M9 14V5a3 3 0 1 1 6 0v9a5 5 0 1 1-6 0M12 11v7M18 6h3m-3 4h2',
  snow:'M12 2v20M3 7l18 10M3 17 21 7M9 4l3 3 3-3M9 20l3-3 3 3M3 11l5-1-1-5M17 19l-1-5 5-1M3 13l5 1-1 5M17 5l-1 5 5 1',
  wind:'M2 8h9a3 3 0 1 0-3-3M2 12h17a3 3 0 1 0-3-3M2 16h9a3 3 0 1 1-3 3',
  cloud:'M7 18a4.5 4.5 0 0 1-.45-9A6.5 6.5 0 0 1 19 10a4 4 0 1 1 0 8H7Z',
  panel:'M2 4h20v16H2zM9 4v16M5 8h1M5 11h1',power:'M12 2v10M6 5a9 9 0 1 0 12 0',
  refresh:'M4 9a8 8 0 0 1 14-3l3 3M21 4v5h-5M20 15a8 8 0 0 1-14 3l-3-3M3 20v-5h5',
  cpu:'M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6 0V2m0 20v-3m-6 0v3M2 9h3m-3 6h3m14 0h3m0-6h-3',
  lock:'M6 10V7a6 6 0 0 1 12 0v3M5 10H19Q21 10 21 12V20Q21 22 19 22H5Q3 22 3 20V12Q3 10 5 10M12 15V17',
  database:'M3 5a9 3 0 0 1 18 0a9 3 0 0 1-18 0M3 5v14a9 3 0 0 0 18 0V5M3 12a9 3 0 0 0 18 0',
  package:'M12 2l9 5v10l-9 5-9-5V7l9-5M3 7l9 5 9-5M12 12v10M7.5 4.5l9 5',
  monitor:'M2 4h20v13H2zM12 17v4M8 21h8',folder:'M2 5h7l2 2h11v13H2z',
  lightbulb:'M9 17h6c0-3 4-4 4-9a7 7 0 0 0-14 0c0 5 4 6 4 9M10 21h4',
  arrow:'M5 19 19 5M6 5h13v13',chart:'M3 3v18h18M7 16l5-6 4 3 5-7',
  search:'M3 10a7 7 0 1 0 14 0 7 7 0 0 0-14 0M15 15l6 6',test:'M8 3h8M10 3v7l-6 9q-1 2 2 2h12q3 0 2-2l-6-9V3M8 14h8',
  code:'M7 7l-5 5 5 5M17 7l5 5-5 5M14 4l-4 16',file:'M5 2h9l5 5v15H5zM14 2v6h5M9 12h6m-6 4h4',
  branch:'M5 2v14M5 16a3 3 0 1 0 .01 0M18 2a3 3 0 1 0 .01 0M18 8q0 7-10 9',
  warning:'M12 2 1 21h22ZM12 9v5m0 3v.2',info:'M3 12a9 9 0 1 0 18 0 9 9 0 0 0-18 0M12 11v5m0-9v.2',
  check:'M4 12l5 5 11-11', close:'M6 6l12 12M18 6 6 18',play:'M6 3v18l14-9Z',pause:'M8 4v16M16 4v16',
  prev:'m15 5-7 7 7 7',next:'m9 5 7 7-7 7',moon:'M21 14A10 10 0 0 1 10 3a9.5 9.5 0 1 0 11 11Z',
  sun:'M7 12a5 5 0 1 0 10 0 5 5 0 0 0-10 0M12 1v2m0 18v2M1 12h2m18 0h2M4 4l1 1m14 14 1 1M4 20l1-1M19 5l1-1',
  curve:'M2 18C6-14 16 38 22 6M2 18l4-15M22 6l-4 15',copy:'M8 8h13v13H8zM4 16H3V3h13v1',
  layers:'M12 2l10 5-10 5L2 7ZM2 12l10 5 10-5M2 17l10 5 10-5'
};
function esc(value) {
  return String(value??'').replace(/[&<>"']/g, c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'})[c]);
}
function icon(name,size=18) {
  const path=typeof name==='string' && own(glyphs,name)?glyphs[name]:glyphs.layers;
  return '<svg width="'+size+'" height="'+size+'" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="'+(size>=30?1.45:1.8)+'"><path d="'+path+'"/></svg>';
}
function statusLabel(s){
  return ({pending:'等待中',running:'执行中',done:'已完成',failed:'失败',blocked:'已阻塞',skipped:'已跳过'})[s]||'';
}
function statusIcon(s='pending'){
  const k=({done:'check',failed:'close',blocked:'pause'})[s];
  return '<span role="img" aria-label="'+statusLabel(s)+'" class="state state-'+s+'">'+(k?icon(k,12):'')+'</span>';
}
const kicker=t=>t?'<div class="kicker">'+esc(t)+'</div>':'';
const small=t=>t?'<div class="bd-detail">'+esc(t)+'</div>':'';
function renderText(d) {
  return '<div class="bd-text '+(d.variant||'heading')+'">'+kicker(d.eyebrow)+
    (d.title?'<h2>'+esc(d.title)+'</h2>':'')+(d.text?'<div>'+esc(d.text)+'</div>':'')+small(d.subtitle)+'</div>';
}
function renderTopics(d) {
  const swatches=['orange','blue','purple','green'];
  return '<div class="bd-topics '+(d.variant||'auto')+'">'+d.items.map((item,i)=>{
    const focus=item.id===d.focus;
    const s=item.status||'pending';
    return '<div class="topic '+(focus?'focus':'')+'" data-key="'+item.id+'">'+statusIcon(s)+
      '<span class="topic-glyph" style="color:var(--'+(item.tone||swatches[i%4])+')">'+icon(item.icon,42)+'</span><span>'+esc(item.label)+'</span></div>';
  }).join('')+'</div>';
}
function renderMetric(d){
  let delta='';
  if (d.value!=null && d.previous!=null && d.previous!==0) {
    const diff=(d.value-d.previous)/Math.abs(d.previous)*100;
    const good=d.better && diff ? ((d.better==='lower')===(diff<0)?'positive':'negative'):'';
    delta='<div class="change '+good+'">'+(diff>0?'↑ ':diff<0?'↓ ':'')+Math.abs(diff).toFixed(1)+'%</div>';
  }
  return kicker(d.label)+'<div class="bd-value">'+esc(d.prefix)+'<span data-value>'+ (d.value??'待测') +'</span>'+
    (d.value!=null?'<small>'+esc(d.unit)+'</small>':'')+'</div>'+delta+small(d.detail);
}
function renderChecklist(d){
  return kicker(d.title)+'<div class="checks">'+d.items.map(item=>
    '<div class="check" data-key="'+item.id+'">'+statusIcon(item.status)+'<div><strong>'+esc(item.label)+'</strong>'+
    (item.attempt>1?'<span class="attempt">第 '+esc(item.attempt)+' 次</span>':'')+small(item.detail)+'</div></div>'
  ).join('')+'</div>';
}
function renderProgress(d){
  const known=d.value!=null;
  const count=known?d.value+' / '+d.total:'进行中';
  return '<div class="bd-progress"><strong>'+esc(d.label)+'</strong><span>'+count+'</span></div>'+
    '<div class="track" role="progressbar" aria-label="'+esc(d.label)+'" '+(known?'aria-valuemin="0" aria-valuemax="'+d.total+'" aria-valuenow="'+d.value+'"':'')+'>'+
    '<i '+(known?'style="width:'+100*d.value/d.total+'%"':'class="unknown"')+'></i></div>';
}
function renderCallout(d){
  const sym=({action:'arrow',success:'check',warning:'warning',error:'warning',info:'info'})[d.kind]||'info';
  return '<div class="notice '+(d.kind||'info')+'"><strong>'+icon(sym,16)+esc(d.title)+'</strong><div>'+esc(d.text)+'</div></div>';
}
function renderSuggestions(d){
  return '<div class="suggestions">'+d.items.map((item,index)=>
    '<button type="button" class="suggestion" data-suggestion="'+index+'">'+icon(item.icon||'lightbulb',19)+'<span><strong>'+esc(item.title)+'</strong>'+small(item.description)+'</span>'+icon('arrow',14)+'</button>'
  ).join('')+'</div>';
}
const templates={text:renderText,topics:renderTopics,metric:renderMetric,checklist:renderChecklist,
  progress:renderProgress,callout:renderCallout,suggestions:renderSuggestions};
function createBlock(id,component,onSuggestion,firstFrame) {
  const host=document.createElement('div');
  const {type,data}=component;
  host.className='piece piece-'+type;
  host.dataset.component=id;
  if(type==='html') drawArtwork(host,data,firstFrame);
  else if(templates[type]) host.innerHTML=templates[type](data);
  if(type==='suggestions')host.addEventListener('click',e=>{
    const btn=e.target.closest('button[data-suggestion]');
    if(btn)onSuggestion(data.items[Number(btn.dataset.suggestion)].prompt);
  });
  return host;
}
`;
