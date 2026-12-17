import {View} from "nsh";
import {Icon, Progress, Spinner, type IconName} from "nsh-longbridge";
import {center} from "./common";

// The track measures completed checks. It never implies account balance.
export function Score(p:{done:number;total:number;pending:boolean}){
  return <View testID="agent-score" style={{flex:1,minWidth:36}}>
    <Progress value={100*p.done/Math.max(1,p.total)} indeterminate={p.pending&&!p.done}
      accessibilityLabel={"已检查 "+p.done+" / "+p.total}/>
  </View>;
}

const indicators:Record<string,IconName>={
  ready:"circle-check",found:"info",login:"user",missing:"minus",client:"download",limited:"triangle-alert"
};
export function StatusMark(p:{kind:string}){
  return <View style={{...center,width:18,height:18}}>
    <If when={p.kind==="checking"} else={
      <Icon name={indicators[p.kind]??"octagon-x"} size="md"
        class={p.kind==="ready"?"text-success":p.kind==="limited"?"text-warning":"text-muted-foreground"}/>
    }>
      <Spinner size="sm" accessibilityLabel="检查中"/>
    </If>
  </View>;
}
