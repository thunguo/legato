// Free-form areas accept a deliberately small, inert subset of HTML and SVG.
// Build fresh nodes in a shadow root, never mount the parsed source or any stylesheets.
export const artworkScript = String.raw`
const allowedHtml = new Set('div section p span strong b em i small code pre br ul ol li h1 h2 h3 h4 table thead tbody th tr td'.split(' '));
const allowedSvg = new Set('svg g path circle rect line ellipse polyline polygon text tspan title desc'.split(' '));
const svgAttrs = new Set(('viewBox fill stroke stroke-width stroke-linecap stroke-linejoin stroke-dasharray stroke-dashoffset '+
  'stroke-opacity fill-opacity fill-rule d transform x y x1 y1 x2 y2 r rx ry cx cy width height dx dy points '+
  'text-anchor font-size font-weight dominant-baseline opacity preserveAspectRatio').split(' '));
const localStyles = new Set(('display color background background-color border border-radius border-color border-width border-style '+
  'font-size font-weight font-style text-align line-height letter-spacing opacity white-space overflow-wrap '+
  'padding padding-inline padding-block padding-top padding-right padding-bottom padding-left '+
  'margin margin-inline margin-block margin-top margin-right margin-bottom margin-left gap flex flex-flow flex-wrap flex-direction '+
  'align-items align-self justify-content grid-template-columns grid-column grid-row width height max-width max-height').split(' '));
function checkStyleValue(value) {
  // No escapes, URLs, imports, custom properties or external references.
  if (!value || value.length>320 || !/^[\w .,+%#()/*-]+$/.test(value) || value.includes('/*'))return false;
  const flat=value.replace(/var\(--(blue|green|orange|purple|red|ink|muted|surface|soft|line)\)/g,'color')
    .replace(/#[a-f\d]{3,8}\b/gi,'color')
    .replace(/\b(rgb|rgba|hsl|hsla|repeat|minmax|clamp|calc|translate|scale|rotate|matrix)\(/gi,'(');
  return !/[\w-]\s*\(|\d{5,}|\d[eE][+-]?\d/.test(flat);
}
function artworkTree(body) {
  const inert=document.createElement('template');
  inert.innerHTML=body;
  let count=0;
  function clean(node,depth=0) {
    ensure(++count<=900 && depth<=20,'自由区域过大或嵌套过深');
    if (node.nodeType===3) return document.createTextNode(node.textContent);
    if (node.nodeType===8) return document.createTextNode('');
    const svg=node.namespaceURI==='http://www.w3.org/2000/svg';
    const name=node.localName;
    ensure(node.nodeType===1 && (svg?allowedSvg:allowedHtml).has(name),'自由区域不支持 <'+name+'>');
    const safe=svg?document.createElementNS(node.namespaceURI,name):document.createElement(name);
    for (const a of node.attributes) {
      if (svg && a.name==='xmlns' && a.value===node.namespaceURI)continue;
      if (a.name==='style') {
        for(const rule of a.value.split(';')) {
          if (!rule.trim()) continue;
          const colon=rule.indexOf(':'), key=rule.slice(0,colon).trim(),value=rule.slice(colon+1).trim();
          ensure(colon>0 && localStyles.has(key) && checkStyleValue(value),'不支持的局部样式 '+key);
          ensure(CSS.supports(key,value),'局部样式值无效 '+key);
          safe.style.setProperty(key,value);
        }
      } else if (a.name==='aria-label' || (a.name==='role' && a.value==='img')) {
        safe.setAttribute(a.name,a.value);
      } else {
        ensure(svg && svgAttrs.has(a.name),'不支持的属性 '+a.name);
        const path=a.name==='d'||a.name==='points';
        ensure(path ? /^[a-z0-9+.,\s-]+$/i.test(a.value) && a.value.length<=20000 : checkStyleValue(a.value),'图形属性无效 '+a.name);
        safe.setAttribute(a.name,a.value);
      }
    }
    for(const child of node.childNodes)safe.append(clean(child,depth+1));
    return safe;
  }
  const frag=document.createDocumentFragment();
  for(const node of inert.content.childNodes)frag.append(clean(node));
  return frag;
}
function drawArtwork(host,d,firstFrame) {
  let content;
  try { content=artworkTree(d.body); }
  catch(error) {
    if(!firstFrame || !d.alt?.trim())throw error;
    host.textContent=d.alt;
    return;
  }
  const shadow=host.attachShadow({mode:'closed'});
  const style=document.createElement('style');
  style.textContent=':host{display:block;contain:layout paint style;isolation:isolate;overflow:auto;max-height:680px;color:var(--ink)}*{box-sizing:border-box}svg{display:block;width:100%;height:auto;max-width:620px;margin:auto}strong{font-size:1.25em}pre{white-space:pre-wrap}';
  shadow.append(style,content);
  if(d.alt){host.setAttribute('role','img');host.setAttribute('aria-label',d.alt)}
}
`;
