import { mount, View } from "nsh";
import { BoardDiagram } from "./ui/runBoard";
import type { BoardCard, BoardObject } from "./ui/generated/protocol.ts";
import type { Client } from "./ui/client";

const rect:BoardObject={id:"cmd",shape:"rect",label:"",source:"t1",parent:null,
  illustration:false,layout:"",tone:"",hidden:false,at:{},x:null,y:null,aspect:[],segments:[]};
const group={...rect,id:"g",source:null,illustration:true,shape:"group",layout:"row"};
const card:BoardCard={
  id:"c1",title:"二分查找",
  facts:[{id:"t1",label:"运行测试",detail:"cargo test",status:"failed",patch_id:null}],
  objects:[rect,group,...["1","3","5"].map(label=>({...rect,id:"n"+label,source:null,label,parent:"g",illustration:true}))],
  edges:[{id:"e",from:"n3",to:"n5",relation:"flow"}],
};
mount(()=> <View style={{padding:14}}><BoardDiagram card={card} c={{} as Client}/></View>);
