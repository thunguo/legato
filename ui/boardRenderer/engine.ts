// A page can mount an independent renderer into each board element.
export const engineScript = String.raw`
const jsonEqual = (a,b) => a === b || JSON.stringify(a) === JSON.stringify(b);
const reduced = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
function buildLayout(spec, find) {
  if (typeof spec === 'string') return find(spec);
  const block=document.createElement('div');
  if (spec.panel) {
    block.className='bd-panel';
    block.append(buildLayout(spec.panel,find));
  } else if (spec.column) {
    block.className='bd-column';
    for (const sub of spec.column) block.append(buildLayout(sub,find));
  } else {
    block.className='bd-group';
    const row=document.createElement('div');
    row.className='bd-row';
    const shares=spec.ratio||spec.row.map(()=>1);
    // CSS tracks below 1fr can leave unused space. Normalise fractional ratios
    // and keep small columns readable even with very different weights.
    const sum=shares.reduce((total,n)=>total+n,0);
    const tracks=shares.map(n=>'minmax(136px,'+(n/sum*shares.length)+'fr)');
    row.style.setProperty('--columns',shares.length>4?'repeat(auto-fit,minmax(150px,1fr))':tracks.join(' '));
    if (shares.length===3 && shares[0]>shares[1] && shares[1]===shares[2]) row.classList.add('lead');
    if (shares.length>3) row.classList.add('many');
    for(const sub of spec.row)row.append(buildLayout(sub,find));
    block.append(row);
  }
  return block;
}
function drawPlot(block,model) {
  if (!model || !['chart','graph'].includes(model.type)) return;
  const width=block.clientWidth;
  if (!width || block.dataset.width===String(width)) return;
  block.dataset.width=String(width);
  block.replaceChildren();
  if(model.type==='graph')renderGraph(block,model.data);
  else renderChart(block,model.data);
}
function positions(board){
  const boxes=new Map();
  for(const [id,node] of board){
    boxes.set(id,node.getBoundingClientRect());
    for(const part of node.querySelectorAll('[data-key]'))boxes.set(id+'/'+part.dataset.key,part.getBoundingClientRect());
  }
  return boxes;
}
function motion(node,before,bounds) {
  if(!before){
    node.animate([{opacity:0,transform:'translateY(6px)'},{opacity:1,transform:'none'}],{duration:210});
    return true;
  }
  const after=node.getBoundingClientRect();
  // A component can grow from a side column to the full row. Limit its
  // starting offset so a wider box never creates a horizontal scrollbar.
  const x=Math.max(bounds.left-after.left,Math.min(before.left-after.left,bounds.right-after.right));
  const y=before.top-after.top;
  if(Math.abs(x)+Math.abs(y)<3)return false;
  node.animate([{transform:'translate('+x+'px,'+y+'px)'},{transform:'none'}],
    {duration:330,easing:'cubic-bezier(.18,.74,.24,1)'});
  return true;
}
function animateChanges(old,scene,nodes,oldBoxes,bounds) {
  for(const [id,node] of nodes) {
    const parts=node.querySelectorAll('[data-key]');
    if(parts.length && oldBoxes.has(id)){
      for(const part of parts)motion(part,oldBoxes.get(id+'/'+part.dataset.key),bounds);
    }else motion(node,oldBoxes.get(id),bounds);
    const el=node.querySelector('[data-value]');
    const a=old?.components[id]?.data.value,b=scene.components[id].data.value;
    if(el && Number.isFinite(a)&&Number.isFinite(b)&&a!==b) {
      const t0=performance.now();
      const digits=Math.min(4,(String(b).split('.')[1]||'').length);
      const tick=now=>{
        if(!el.isConnected)return;
        const ratio=Math.min(1,Math.max(0,(now-t0)/380));
        el.textContent=ratio===1?b:(a+(b-a)*(1-(1-ratio)**3)).toFixed(digits);
        if(ratio<1)requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    }
  }
}
// A reusable board owns one run. The host decides how to handle suggestions.
// Stage all changed components before touching the visible DOM.
function createBoard(mount,onSuggestion=()=>{}) {
  let current=null,blocks=new Map();
  const observer=new ResizeObserver(entries=>{
    for(const {target} of entries){
      const id=target.dataset.component;
      if(blocks.get(id)===target)drawPlot(target,current?.components[id]);
    }
  });
  function paint(next,reset){
    const old=reset?null:current;
    const shown=validateLayout(next.layout,next.components);
    const nextBlocks=new Map();
    for(const [id,part] of Object.entries(next.components)){
      // A full snapshot can retain inactive artwork. Parse it only when
      // displayed so a rejected drawing cannot poison later layouts.
      if(!shown.has(id))continue;
      const same=old && jsonEqual(old.components[id],part);
      const block=(same && blocks.get(id)) || createBlock(id,part,onSuggestion,!current);
      nextBlocks.set(id,block);
    }
    // An offscreen WKWebView may suspend animations at frame zero. Always
    // paint a complete first frame, even when the window is in the background.
    const animate=old && !document.hidden && !reduced() && typeof mount.animate==='function';
    const before=animate?positions(blocks):null;
    mount.classList.toggle('bd-animate',Boolean(animate));
    for(const [id,node] of blocks){
      if(nextBlocks.get(id)!==node)observer.unobserve(node);
    }
    if(!old || !jsonEqual(old.layout,next.layout)){
      mount.replaceChildren(buildLayout(next.layout,id=>nextBlocks.get(id)));
    }else{
      for(const [id,node] of nextBlocks)if(node!==blocks.get(id))blocks.get(id).replaceWith(node);
    }
    blocks=nextBlocks;
    current=next;
    for(const [id,node] of blocks){
      const part=next.components[id];
      if(part.type==='graph'||part.type==='chart'){
        drawPlot(node,part);
        observer.observe(node);
      }
    }
    if(animate)animateChanges(old,next,blocks,before,mount.getBoundingClientRect());
    return next;
  }
  return {
    load:scene=>paint(mergeScene(null,scene),true),
    apply:patch=>paint(mergeScene(current,patch),false),
    seek:scene=>paint(mergeScene(null,scene),false),
    get scene(){return current},
    dispose(){observer.disconnect();mount.replaceChildren();blocks.clear();current=null}
  };
}
`;
