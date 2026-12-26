import type {BoardCard,BoardObject} from "./generated/protocol.ts";

export type Box = {object:BoardObject; x:number; y:number; w:number; h:number; caption:boolean};
export type Drawing = {boxes:Box[]; height:number};
const gap=14;
const clamp=(x:number,max:number)=>Math.max(0,Math.min(x,max));
function overlaps(a:Box,b:Box) {
  return a.x<b.x+b.w+6 && a.x+a.w+6>b.x && a.y<b.y+b.h+6 && a.y+a.h+6>b.y;
}

// A card's logical order never depends on the window width. Local planes retain
// their coordinate system; only the points, not text sizes, scale with the group.
export function layoutCard(card:BoardCard,width:number):Drawing {
  const facts=new Map((card.facts??[]).map(f=>[f.id,f]));
  const children=new Map<string,BoardObject[]>();
  for(const o of card.objects)if(!o.hidden){
    const key=o.parent??"";
    const list=children.get(key)??[];list.push(o);children.set(key,list);
  }
  function arrange(group:BoardObject|undefined,available:number):Drawing {
    const items=children.get(group?.id??"")??[];
    const layout=group?.layout??"row";
    const plane=layout==="plane";
    const inner=plane?Math.min(available*2,Math.max(88,available*(group?.aspect[1]??1)/(group?.aspect[0]??1))):0;
    const columns=Math.min(Math.max(1,Math.floor((available+gap)/110)),Math.ceil(Math.sqrt(items.length||1)));
    const gridWidth=(available-gap*(columns-1))/columns;
    const boxes:Box[]=[], roots:Box[]=[];
    let x=0,y=0,bottom=inner;
    for(const o of items) {
      const fact=o.source?facts.get(o.source):undefined;
      const label=fact?.label??o.label;
      const isGroup=o.shape==="group";
      const caption=o.illustration&&!group?.illustration;
      const isPath=o.shape==="path";
      const padding=Math.min(12,available/8);
      const heading=isGroup && (caption||label)?32:padding;
      const natural=Math.max(36,Array.from(label).reduce((n,c)=>n+(c.charCodeAt(0)>255?13:7),0)+24);
      const w=Math.min(available,isPath?available:layout==="grid"?gridWidth:isGroup?available:fact?Math.max(180,Math.min(260,natural+64)):natural+(caption?46:0)+(o.shape==="diamond"?44:0));
      const nested=isGroup?arrange(o,w-padding*2):undefined;
      const lines=Math.min(3,Math.ceil((natural-24)/Math.max(1,w-16)));
      const textHeight=Math.max(1,lines)*18+10;
      const h=nested?heading+nested.height+padding:isPath?inner:fact?72:
        o.shape==="diamond"?Math.max(66,textHeight+24):o.shape==="text"?textHeight:Math.max(38,textHeight);
      const a=Object.keys(o.at)[0],target=a?roots.find(r=>r.object.id===o.at[a]):undefined;
      if(layout==="column"||x+w>available+0.5){x=0;y=roots.length?bottom+gap:0;}
      let left=x,top=y;
      if(plane){
        left=isPath?0:clamp((o.x??500)/1000*available-w/2,available-w);
        top=isPath?0:clamp((o.y??500)/1000*inner-h/2,inner-h);
      }else if(target){
        left=target.x+(target.w-w)/2;top=target.y+(target.h-h)/2;
        if(a==="above")top=target.y-h-gap;
        if(a==="below")top=target.y+target.h+gap;
        if(a==="right_of")left=target.x+target.w+gap;
        if(a==="left_of")left=target.x-w-gap;
        left=clamp(left,available-w);
      }
      const box:Box={object:o,x:left,y:top,w,h,caption};
      // Preserve earlier objects, move only the new one to a free row.
      if(!plane||!isPath){
        while(true){
          const hit=roots.find(r=>r.object.shape!=="path"&&overlaps(r,box));
          if(!hit)break;
          box.y=a==="above"?hit.y-h-gap:hit.y+hit.h+gap;
        }
      }
      roots.push(box);boxes.push(box);
      if(nested)for(const child of nested.boxes)boxes.push({...child,x:child.x+box.x+padding,y:child.y+box.y+heading});
      bottom=Math.max(bottom,box.y+h);
      if(!target){x=box.x+w+gap;y=box.y;}
    }
    const offset=-Math.min(0,...boxes.map(b=>b.y));
    if(offset)for(const b of boxes)b.y+=offset;
    return {boxes,height:bottom+offset};
  }
  return arrange(undefined,Math.max(1,width));
}

export function connector(a:Box,b:Box){
  const x=a.x+a.w/2,y=a.y+a.h/2,u=b.x+b.w/2,v=b.y+b.h/2;
  const vertical=Math.abs(y-v)>Math.abs(x-u)*0.55;
  if(vertical){
    const start=y+Math.sign(v-y)*a.h/2,end=v-Math.sign(v-y)*b.h/2;
    return {x,y:start,u,v:end,dx:0,dy:Math.sign(v-y)};
  }
  return {x:x+Math.sign(u-x)*a.w/2,y,u:u-Math.sign(u-x)*b.w/2,v,dx:Math.sign(u-x),dy:0};
}
