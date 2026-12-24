import { List, Text, View, computed, effect, signal, linkedSignal } from "nsh";
import { Button as ActionButton } from "nsh-longbridge";
import { type Client, nameOf, type Session } from "./client";
import { Icon, motion, muted, quiet, row, singleLine, tabular, text, theme as t } from "./common";
import { radii, actionLayout } from "./design";
import type { ThreadPreview } from "./generated/protocol.ts";
import { tr } from "./i18n/index.ts";
import { elapsed, isLive, parallelOrder, state } from "./stores/parallelLogic.ts";
import { previewRows, v2ThreadUuidForSession } from "./v2Bridge";

const height = 116;
const duration = 460;
type Card = { preview: ThreadPreview; session: Session };

function status(p:ThreadPreview) {
  switch (state(p)) {
    case "waiting_approval": return { label:tr("等待确认","Needs input"), color:t().warning, detail:p.waiting_question || tr("等待用户确认","Waiting for your decision") };
    case "failed": return { label:tr("失败","Failed"), color:t().danger, detail:tr("查看失败详情","View failure details") };
    case "queued": return { label:tr("排队中","Queued"), color:t().queue, detail:tr("等待开始执行","Waiting to start") };
    case "running": {
      const agent = p.agent_id ? nameOf(p.agent_id) + " · " : "";
      return { label:tr("执行中","Running"), color:t().primary, detail:agent + (p.current_action || tr("正在处理…","Working…")) };
    }
    case "succeeded": return { label:tr("已完成","Completed"), color:t().success, detail:tr("执行结束，查看结果","View result") };
    case "cancelled": return { label:tr("已停止","Stopped"), color:t().muted, detail:tr("用户已停止执行","Stopped by user") };
    case "interrupted": return { label:tr("已中断","Interrupted"), color:t().muted, detail:tr("执行中断，可查看进度","View interrupted task") };
  }
}

type Movement = {order:string[]; offsets:Map<string,number>; top:string};

export function ParallelSidebar(props:{c:Client}) {
  const hovered = signal(false);
  type Layout = {cards:Card[]; movement:Movement};
  const layout = computed<Layout>((last:Layout|undefined) => {
    const c = props.c;
    const previews = previewRows();
    const entries = new Map<string,Card>();
    for (const session of c.data().sessions) {
      if (session.hidden || session.archived) continue;
      const id = v2ThreadUuidForSession(session.session);
      const preview = id && previews.get(id);
      if (preview) entries.set(id,{session,preview});
    }
    const previous = last?.movement.order ?? [];
    const order = parallelOrder(Array.from(entries.values(), v=>v.preview), previous, hovered());
    const cards = order.map(id => entries.get(id)!);
    // A clock tick or a new stage label must never restart a move.
    if (last && order.length === previous.length && order.every((id,i) => id === previous[i])) {
      return {cards,movement:last.movement};
    }
    const old = new Map(previous.map((id,i) => [id,i]));
    const offsets = new Map<string,number>();
    let top = "";
    if (!quiet()) order.forEach((id,i) => {
      const delta = ((old.get(id) ?? i) - i) * height;
      if (delta) offsets.set(id,delta);
      if (delta > (offsets.get(top) ?? 0)) top = id;
    });
    return {cards,movement:{order,offsets,top}};
  });
  const cards = () => layout().cards;
  const movement = computed(() => layout().movement);
  const offsets = linkedSignal(() => movement().offsets);
  const lifted = linkedSignal(() => movement().top);
  effect(() => {
    if (!movement().offsets.size) return;
    const frame = requestAnimationFrame(() => offsets.set(new Map()));
    const timer = setTimeout(() => lifted.set(""),duration);
    return () => { cancelAnimationFrame(frame); clearTimeout(timer); };
  });

  const ticking = computed(() => cards().some(v => isLive(v.preview)));
  const clock = linkedSignal(() => { ticking(); return Date.now(); });
  effect(() => {
    if (!ticking()) return;
    const interval = setInterval(() => clock.set(Date.now()),1000);
    return () => clearInterval(interval);
  });

  return <List testID="parallel-cards" each={cards()} keyExtractor={item=>item.preview.thread_id}
    style={{flex:1,marginTop:6}} estimatedItemSize={height}
    onMouseEnter={()=>hovered.set(true)} onMouseLeave={()=>hovered.set(false)}
    empty={<View style={{padding:12}}><Text style={muted()}>{tr("暂无会话","No chats yet")}</Text></View>}>
    {item => {
      const p = () => item().preview;
      const id = () => p().thread_id;
      const active = () => props.c.page() === "chat" && props.c.sid() === item().session.session;
      const meta = computed(() => status(p()));
      const input = () => p().last_user_message || "—";
      const summary = () => p().stage_summary || item().session.title;
      const offset = () => offsets().get(id()) ?? 0;
      const lift = () => lifted() === id();
      return <View style={{height,paddingBottom:8,zIndex:lift()?1:0,
        transform:[{translateY:offset()},{scale:lift()?1.012:1}],...motion(offset()?0:duration,"transform")}}>
        <ActionButton variant="ghost" testID={"parallel-"+item().session.session} selected={active()}
          onPress={()=>{if (!active()) props.c.switchTo(item().session.session);}}
          accessibilityLabel={[input(),summary(),meta().detail,meta().label].join(" · ")}
          style={[actionLayout.stack,{justifyContent:"center",height:height-8,
            gap:5,paddingHorizontal:10,borderRadius:radii.sheet,borderWidth:1,
            borderColor:active()?t().primary:lift()?t().primaryBorder:t().line,
            backgroundColor:active()?t().selected:lift()?t().raised:t().paper}]}>
          <View tooltip={input()} style={{alignSelf:"flex-end",maxWidth:"95%",paddingHorizontal:9,paddingVertical:4,
            borderRadius:radii.sheet,borderBottomRightRadius:radii.mark,backgroundColor:t().faint}}>
            <Text style={{...text(12,450,t().copy),numberOfLines:1}}>{singleLine(input())}</Text>
          </View>
          <View tooltip={summary()} style={{...row,gap:5}}>
            <Icon name="layers" size={12} color={t().copy}/>
            <Text style={{...text(13,600),numberOfLines:1,flex:1}}>{singleLine(summary())}</Text>
          </View>
          <View tooltip={meta().detail} style={{...row,gap:5}}>
            <Icon name="activity" size={12}/>
            <Text style={{...muted(12),numberOfLines:1,flex:1}}>{singleLine(meta().detail)}</Text>
          </View>
          <View style={{...row,gap:5}}>
            <View style={{width:6,height:6,borderRadius:radii.round,backgroundColor:meta().color}}/>
            <Text style={{...text(11,540,meta().color),flex:1}}>{meta().label}</Text>
            <Text style={{...muted(11),...tabular}}>{elapsed(p(),isLive(p())?clock():0)}</Text>
          </View>
        </ActionButton>
      </View>;
    }}
  </List>;
}
