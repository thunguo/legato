import {Picker} from "nsh";
import {request,type Client,type Material} from "./client";
type Incoming=File|{path:string;name:string};
const max=4*1024*1024;
async function read(space:string,item:Incoming){
  if("path" in item)return request<Material>("media",{_space:space,...item});
  if(item.size>max)throw Error("单张图片上限 4 MiB，文本上限 192 KiB");
  const bytes=new Uint8Array(await item.arrayBuffer());
  let binary="";
  for(let i=0;i<bytes.length;i+=8192)binary+=String.fromCharCode(...bytes.subarray(i,i+8192));
  return request<Material>("media",{_space:space,name:item.name||"剪贴板图片.png",base64:btoa(binary)});
}
export async function addAttachments(c:Client,get:()=>Promise<Incoming[]>){
 if(c.pending()||c.importing())return;
 const dest=c.sid(),root=c.cwd(),space=c.desk().id;
 const parts:Material[]=[];
 let added=false;
 c.importing.set(true);
 try{
   const files=await get();
   if(files.length>8)throw Error("每次最多选择 8 个文件");
   for(const file of files)parts.push(await read(space,file));
   if(dest!==c.sid()||root!==c.cwd()||space!==c.desk().id)throw Error("会话已切换，附件未加入。请在目标会话重新选择。");
   if(parts.length)added=c.addFiles(parts);
 }catch(e){c.error.set((e as Error).message)}
 finally{
   if(!added)await c.discardImport(space,parts);
   c.importing.set(false);
 }
}
export function chooseFiles(c:Client){
 void addAttachments(c,async()=>{
  const picks=await Picker.pickFiles({multiple:true,limit:8,maxSize:max});
  return picks.map(p=>{if(!p.file)throw Error(p.name+" 超过上限，请缩小文件");return p.file});
 });
}
export function receiveFiles(c:Client,files:File[],uris:string[],oversize:boolean){
 if(!oversize&&!files.length&&!uris.length)return;
 void addAttachments(c,async()=>{
   if(oversize)throw Error("文件太大，单张图片上限 4 MiB，文本上限 192 KiB");
   if(files.length)return files;
   return uris.map(uri=>{
      if(!/^file:\/\/(localhost)?\//.test(uri))throw Error("请拖入本机文件");
      const path=decodeURIComponent(uri.replace(/^file:\/\/(localhost)?/,""));
      return {path,name:path.split("/").pop()||"文件"};
   });
 });
}
