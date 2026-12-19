import type {InputPastedFile} from "nsh-longbridge";
import {Picker} from "nsh";
import {request,type Client,type Material} from "./client";
type Incoming=File|InputPastedFile|{path:string;name:string}|{failure:string;name:string};
let sequence=0;
const max=4*1024*1024;
async function read(space:string,item:Incoming){
  if("failure" in item)throw Error(item.failure);
  if("path" in item){
    const result=await request<Material>("media",{_space:space,...item});
    return {...result,parent:item.path.split("/").at(-2)};
  }
  if(item.size>max)throw Error("单张图片上限 4 MiB，文本上限 192 KiB");
  const bytes="data" in item?item.data:new Uint8Array(await item.arrayBuffer());
  let binary="";
  for(let i=0;i<bytes.length;i+=8192)binary+=String.fromCharCode(...bytes.subarray(i,i+8192));
  return request<Material>("media",{_space:space,name:item.name||"剪贴板图片.png",base64:btoa(binary)});
}
export async function addAttachments(c:Client,get:()=>Promise<Incoming[]>){
 if(c.pending()||c.importing())return;
 const origin=c.importScope(),space=c.desk().id;
 const parts:Material[]=[];
 let added=false;
 c.importing.set(true);
 try{
   const files=await get();
   if(files.length>8)throw Error("每次最多选择 8 个文件");
   for(const file of files){
     if(origin!==c.importScope())break;
     try{parts.push(await read(space,file))}
     catch(e){
       if(origin!==c.importScope())break;
       const id=++sequence;
       const retry=()=>{
         if(origin!==c.importScope()||c.pending()||c.importing())return;
         c.importIssues.update(a=>a.filter(v=>v.id!==id));
         void addAttachments(c,async()=>[file]);
       };
       c.importIssues.update(a=>[...a,{id,name:file.name||"图片",message:(e as Error).message,retry:"failure" in file?undefined:retry}]);
     }
   }
   if(origin===c.importScope()&&parts.length){
     added=c.addFiles(parts);
     if(!added)throw Error(c.error()||"导入失败，请重新选择");
   }
 }catch(e){
   if(origin===c.importScope()){
     const message=(e as Error).message;
     c.importIssues.update(a=>[...a,{id:++sequence,name:"未导入的附件",message}]);
     c.error.set("");
   }
 }
 finally{
   if(!added)await c.discardImport(space,parts);
   c.importing.set(false);
 }
}
export function chooseFiles(c:Client){
 void addAttachments(c,async()=>{
  const picks=await Picker.pickFiles({multiple:true,limit:8,maxSize:max});
  return picks.map(p=>p.file||{name:p.name,failure:"超过上限，请缩小文件后重新选择"});
 });
}
export function receiveFiles(c:Client,files:(File|InputPastedFile)[],uris:string[],oversize:boolean){
 if(!oversize&&!files.length&&!uris.length)return;
 void addAttachments(c,async()=>{
   const skipped=oversize?[{name:"未导入的附件",failure:"图片上限 4 MiB，文本上限 192 KiB，请缩小后重新选择"}]:[];
   if(files.length||oversize)return [...files,...skipped];
   return uris.map(uri=>{
      if(!/^file:\/\/(localhost)?\//.test(uri))return {name:"链接",failure:"请拖入本机文件"};
      try{
        const path=decodeURIComponent(uri.replace(/^file:\/\/(localhost)?/,""));
        return {path,name:path.split("/").pop()||"文件"};
      }catch{return {name:"路径",failure:"无法识别文件名，请重新选择"}}
   });
 });
}
