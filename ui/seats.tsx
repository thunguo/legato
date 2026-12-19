import { Button as ActionButton, Popover } from "nsh-longbridge";
import { Scroll, View, Text } from "nsh";
import { type Client, nameOf } from "./client";
import { levelName, modelFor, modelSummary, seatAlias } from "./workbench";
import { muted, row, text, theme as t } from "./common";

export function SeatChips(p:{c:Client}){
  const {c}=p;
  const seats=()=>c.called();
  function rewrite(seat:{harness:string;label:string;start:number;end:number},n:number){
    const token="@"+seatAlias(seat.harness,seat.label)+(n>1?" "+n:"");
    const value=c.draft();
    c.draft.set(value.slice(0,seat.start)+token+value.slice(seat.end));
  }
  return <View style={{...row,gap:6,flexWrap:"wrap",paddingHorizontal:8,paddingTop:8}}>
    <Each of={seats()}>{seat=>{
      const title=()=>seat().label+(seat().n>1?" "+seat().n:"");
      const summary=()=>modelSummary([{harness:seat().harness,model:seat().model,effort:seat().effort,access:"read"}],c.catalog()," · ");
      const caption=()=>seat().ambiguous?"选择是哪一位":[summary(),seat().once?"只这一轮":""].filter(Boolean).join(" · ");
      const models=()=>[{id:"",title:"默认",levels:[] as string[]},...(c.catalog()[seat().harness]||[])];
      const known=()=>{
        const members=c.multi()?c.team().filter(item=>item.harness===seat().harness).length:c.target()===seat().harness?1:0;
        return Math.max(members,2);
      };
      const current=()=>modelFor({harness:seat().harness,model:seat().model},c.catalog());
      return <Popover placement="top" align="start" trigger={
        <ActionButton variant="ghost" size="sm" testID={"seat-"+seat().harness+"-"+(seat().n||0)} accessibilityLabel={title()+" "+caption()}>
          <Text style={text(12.5,560)}>{title()}</Text>
          <Text style={muted(12)}>{caption()}</Text>
        </ActionButton>
      }>
        <View style={{width:280,gap:4,padding:4}}>
          <If when={seat().ambiguous} else={
            <View style={{gap:4}}>
              <Scroll style={{maxHeight:220}}>
                <Each of={models()}>{model=>
                  <ActionButton variant="ghost" size="sm" testID={"seat-model-"+seat().harness+"-"+(model().id||"default")} accessibilityLabel={model().title} selected={(seat().model||"")===model().id} onPress={()=>c.tuneSeat(seat().harness,seat().n||1,{model:model().id})}>
                    {model().title}
                  </ActionButton>
                }</Each>
              </Scroll>
              <View style={{...row,gap:4,flexWrap:"wrap"}}>
                <Each of={current()?.levels||[]}>{level=>
                  <ActionButton variant="ghost" size="sm" testID={"seat-effort-"+level()} accessibilityLabel={levelName(level())} selected={seat().effort===level()} onPress={()=>c.tuneSeat(seat().harness,seat().n||1,{effort:level()})}>
                    {levelName(level())}
                  </ActionButton>
                }</Each>
              </View>
              <ActionButton variant="outline" size="sm" testID={"seat-once-"+seat().harness} onPress={()=>c.tuneSeat(seat().harness,seat().n||1,{once:!seat().once})}>
                {seat().once?"改为记住":"只这一轮"}
              </ActionButton>
            </View>
          }>
            <Each of={Array.from({length:known()},(_,i)=>i+1)}>{n=>
              <ActionButton variant="ghost" size="sm" testID={"seat-pick-"+n()} accessibilityLabel={nameOf(seat().harness)+" "+n()} onPress={()=>rewrite(seat(),n())}>
                {nameOf(seat().harness)+" "+n()}
              </ActionButton>
            }</Each>
            <ActionButton variant="ghost" size="sm" testID="seat-new" onPress={()=>rewrite(seat(),known()+1)}>再开一个</ActionButton>
          </If>
        </View>
      </Popover>;
    }}</Each>
  </View>;
}
