// Pure scene reducer shared by the offline page and protocol tests.
// Keep web scripts as data. NSH packages JavaScript as bytecode on the desktop.
export const protocolScript = String.raw`
const kinds = new Set(['text','topics','metric','checklist','progress','graph','chart','callout','suggestions','html']);
const states = new Set(['pending','running','done','failed','blocked','skipped']);
const tones = new Set(['blue','orange','purple','green','red']);
const own = (o,k) => Object.prototype.hasOwnProperty.call(o,k);
const record = x => x !== null && typeof x === 'object' && !Array.isArray(x);
const isId = x => typeof x === 'string' && /^[a-zA-Z0-9_-]{1,64}$/.test(x)
  && !['__proto__','prototype','constructor'].includes(x);
function ensure(ok, message) {
  if (!ok) throw new Error(message);
}
function validateData(id, type, d) {
  const check = (ok, message) => ensure(ok, id + ' · ' + message);
  const list = x => Array.isArray(x) && x.length > 0 && x.length <= 100;
  const label = x => typeof x === 'string' && x.trim().length > 0 && x.length <= 2000;
  const finite = n => Number.isFinite(n) && Math.abs(n) <= 1e15;
  const oneOf = (v, allowed) => v === undefined || allowed.includes(v);
  const optionalText = (obj, keys) => keys.every(k=>obj[k]==null || (typeof obj[k]==='string' && obj[k].length<=2000));
  check(record(d), 'data 应为对象');
  check(optionalText(d,['title','text','eyebrow','subtitle','unit','prefix','detail','alt']), '文字字段应为字符串');
  if (type === 'text') {
    check(label(d.title) || label(d.text), '需要 title 或 text');
    check(oneOf(d.variant,['body','caption','hero','heading']), '未知文字样式');
  }
  if (type === 'metric') check(label(d.label) && (d.value === null || finite(d.value)) &&
    (d.previous == null || finite(d.previous)) && oneOf(d.better,['higher','lower']), '指标需要名称和数值，待测可填 null');
  if (type === 'callout') check(label(d.text) && oneOf(d.kind,['info','warning','success','error','action']), '提示内容或类型无效');
  if (type === 'progress') {
    check(label(d.label), '缺少进度名称');
    if (d.value != null) check(finite(d.value) && finite(d.total) && d.total > 0 && d.value >= 0 && d.value <= d.total, '请核对进度值和总数');
  }
  if (type === 'suggestions') check(list(d.items) && d.items.every(x=>record(x) && label(x.title) && label(x.prompt) && optionalText(x,['description'])), '请提供建议标题和提示词');
  if (type === 'html') check(typeof d.body === 'string' && d.body.length > 0 && d.body.length <= 64000, '需要有效的局部 HTML');
  if (type === 'chart') {
    check(['bar','line','pie','ring'].includes(d.kind), '图表类型应为 bar、line、pie 或 ring');
    if (d.kind === 'ring') {
      const max = d.max ?? 100;
      check(finite(d.value) && finite(max) && max > 0 && d.value >= 0 && d.value <= max, '环形图超出范围');
    } else {
      check(list(d.values) && d.values.every(x=>record(x) && label(x.label) && finite(x.value) &&
        (x.id==null || isId(x.id)) && (x.tone==null || tones.has(x.tone))), '需要有效的标签与数值');
      if (d.kind === 'pie') check(d.values.every(x=>x.value >= 0) && d.values.some(x=>x.value > 0), '饼图数值需要非负且合计大于零');
    }
  }
  if (type === 'checklist' || type === 'topics' || type === 'graph') {
    const items = type === 'graph' ? d.nodes : d.items;
    check(list(items), '缺少条目或数量过多');
    const ids = new Set();
    for (const x of items) {
      check(record(x) && isId(x.id) && !ids.has(x.id) && label(x.label), '需要唯一的条目 ID 和文字');
      check(optionalText(x,['detail','note']) && (x.attempt==null || (Number.isSafeInteger(x.attempt) && x.attempt>0)), '条目说明或尝试次数无效');
      check(x.status === undefined || states.has(x.status), '未知状态');
      check(x.tone === undefined || tones.has(x.tone), '未知颜色');
      check(oneOf(x.shape,['rect','folder','database','decision']), '未知节点形状');
      ids.add(x.id);
    }
    if (type==='topics') check(oneOf(d.variant,['compact','expanded','auto']) && (d.focus==null || ids.has(d.focus)), '方向样式或当前焦点无效');
    if (type==='graph') check(oneOf(d.direction,['right','down']) && Array.isArray(d.edges) && d.edges.length<=200 &&
      d.edges.every(e=>record(e) && ids.has(e.from) && ids.has(e.to) && optionalText(e,['label'])), '请检查关系图方向和连线端点');
  }
}
function validateLayout(layout, components) {
  const seen = new Set();
  let n = 0;
  function visit(x, depth) {
    ensure(depth<=12 && ++n<=160,'布局层级或节点数过多');
    if (typeof x === 'string') {
      ensure(isId(x) && own(components,x),'未定义的组件 ' + x);
      ensure(!seen.has(x),'组件在布局中重复出现 ' + x);
      seen.add(x);
      return;
    }
    ensure(record(x),'布局应使用组件 ID 或容器');
    const keys = Object.keys(x).filter(k=>k!=='ratio');
    const k = keys[0];
    ensure(keys.length===1 && ['panel','column','row'].includes(k),'布局容器仅支持 row、column 和 panel');
    if (own(x,'ratio')) ensure(k==='row' && Array.isArray(x.ratio) && x.ratio.length===x.row?.length &&
      x.ratio.every(value=>Number.isFinite(value)&&value>0&&value<=100),'ratio 需要与列数一致的正数');
    if (k==='panel') return visit(x.panel,depth+1);
    ensure(Array.isArray(x[k]) && x[k].length, '布局容器不能为空');
    for (const child of x[k]) visit(child,depth+1);
  }
  visit(layout,0);
  return seen;
}
// A layout is always a full replacement. An omitted field stays intact.
// Arrays describe complete, ordered collections. Each item keeps its own ID.
function mergeScene(old, patch) {
  ensure(record(patch) && Object.keys(patch).length && Object.keys(patch).every(k=>k==='layout'||k==='components'),
    '只接受 layout 和 components');
  ensure(!own(patch,'components') || record(patch.components), 'components 应按 ID 组织');
  const components = Object.assign(Object.create(null),old?.components);
  for(const [id,input] of Object.entries(patch.components || {})) {
    ensure(isId(id) && record(input) && record(input.data) && Object.keys(input).every(k=>k==='type'||k==='data'), '请检查组件 ID、类型和 data');
    const prev=components[id];
    const type=own(input,'type')?input.type:prev?.type;
    ensure(kinds.has(type) && (!prev || prev.type===type),id+' · 新组件需要类型，改变类型请使用新 ID');
    const data={...prev?.data,...input.data};
    validateData(id,type,data);
    components[id]={type,data};
  }
  ensure(Object.keys(components).length <= 96,'本轮组件过多');
  const layout = own(patch,'layout')?patch.layout:old?.layout;
  validateLayout(layout,components);
  const scene = {layout,components};
  ensure(JSON.stringify(scene).length<=480000,'画面数据过大');
  return scene;
}
function snapshotAt(example, step) {
  let scene = null;
  for (let i=0; i<=step; i++) scene = mergeScene(scene,example.steps[i].patch);
  return scene;
}
`;
